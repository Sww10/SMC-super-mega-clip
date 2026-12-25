// smc-audio-sources.cpp
//
// OBS plugin for SMC: four native audio sources ("smc_audio_track", track = 1..4)
// fed by a built-in capture engine that uses WASAPI Process Loopback.
//
//   Track 1  Game     : process tree of the detected game (config: game_exe / game_pid)
//   Track 2  Discord  : process tree(s) of Discord
//   Track 3  Mic      : WASAPI capture endpoint (default or chosen device)
//   Track 4  Other    : every remaining audio-producing application, captured
//                       one process-group at a time and mixed (NO desktop loopback,
//                       NO subtraction)
//
// Control channel with the Python app (no obs-websocket API needed):
//   <control_dir>\config.ini   Python -> engine   (key=value lines, UTF-8)
//   <control_dir>\status.json  engine -> Python   (health, levels, sources)
// control_dir is passed as the "control_dir" setting of each source.
//
// STATUS: builds without warnings (MSVC 19.44, /W3) and was checked in OBS 33.0.1 on
// 2026-12-12: a "game" tone landed only on track 1, another app's tone only on track 4.

#define NOMINMAX
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#include <mmsystem.h>
#include <audioclient.h>
#include <audioclientactivationparams.h>
#include <audiopolicy.h>
#include <avrt.h>
#include <mmdeviceapi.h>
#include <tlhelp32.h>
#include <wrl/client.h>
#include <wrl/implements.h>

#include <obs-module.h>
#include <util/platform.h>

#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <map>
#include <memory>
#include <mutex>
#include <set>
#include <string>
#include <thread>
#include <unordered_map>
#include <unordered_set>
#include <vector>

using Microsoft::WRL::ComPtr;

OBS_DECLARE_MODULE()

namespace {

constexpr UINT32 kRate = 48000;
constexpr UINT16 kCh = 2;
constexpr size_t kTickFrames = 480;  // 10 ms
constexpr DWORD kMinBuild = 19041;   // process loopback is unavailable before this
constexpr size_t kMaxOtherCaptures = 16;
constexpr const char *kVersion = "smc-audio 1.0";

// ------------------------------------------------------------------ utils
uint64_t NowMs() { return GetTickCount64(); }

std::wstring Lower(std::wstring s) {
	for (auto &c : s)
		c = static_cast<wchar_t>(towlower(c));
	return s;
}

std::wstring Utf8ToW(const std::string &s) {
	if (s.empty())
		return L"";
	int n = MultiByteToWideChar(CP_UTF8, 0, s.data(), (int)s.size(), nullptr, 0);
	std::wstring w(n, L'\0');
	MultiByteToWideChar(CP_UTF8, 0, s.data(), (int)s.size(), &w[0], n);
	return w;
}

std::string WToUtf8(const std::wstring &w) {
	if (w.empty())
		return "";
	int n = WideCharToMultiByte(CP_UTF8, 0, w.data(), (int)w.size(), nullptr, 0, nullptr, nullptr);
	std::string s(n, '\0');
	WideCharToMultiByte(CP_UTF8, 0, w.data(), (int)w.size(), &s[0], n, nullptr, nullptr);
	return s;
}

std::string JsonEsc(const std::string &s) {
	std::string o;
	for (unsigned char c : s) {
		if (c == '"' || c == '\\') {
			o += '\\';
			o += (char)c;
		} else if (c < 0x20) {
			char b[8];
			snprintf(b, sizeof b, "\\u%04x", c);
			o += b;
		} else
			o += (char)c;
	}
	return o;
}

DWORD WindowsBuild() {
	using Fn = LONG(WINAPI *)(OSVERSIONINFOW *);
	HMODULE nt = GetModuleHandleW(L"ntdll.dll");
	if (!nt)
		return 0;
	auto fn = reinterpret_cast<Fn>(GetProcAddress(nt, "RtlGetVersion"));
	if (!fn)
		return 0;
	OSVERSIONINFOW vi{};
	vi.dwOSVersionInfoSize = sizeof vi;
	return fn(&vi) == 0 ? vi.dwBuildNumber : 0;
}

inline float SoftClip(float x) {
	float a = fabsf(x);
	if (a <= 0.9f)
		return x;
	float o = 0.9f + 0.1f * tanhf((a - 0.9f) / 0.1f);
	return x < 0 ? -o : o;
}

// ------------------------------------------------------------------ SPSC ring
class Ring {
public:
	explicit Ring(size_t cap_pow2) : buf_(cap_pow2), mask_(cap_pow2 - 1) {}
	size_t Write(const float *p, size_t n) {
		uint64_t w = w_.load(std::memory_order_relaxed);
		uint64_t r = r_.load(std::memory_order_acquire);
		size_t space = buf_.size() - (size_t)(w - r);
		if (n > space)
			n = space;
		for (size_t i = 0; i < n; ++i)
			buf_[(w + i) & mask_] = p[i];
		w_.store(w + n, std::memory_order_release);
		return n;
	}
	void WriteZeros(size_t n) {
		uint64_t w = w_.load(std::memory_order_relaxed);
		uint64_t r = r_.load(std::memory_order_acquire);
		size_t space = buf_.size() - (size_t)(w - r);
		if (n > space)
			n = space;
		for (size_t i = 0; i < n; ++i)
			buf_[(w + i) & mask_] = 0.f;
		w_.store(w + n, std::memory_order_release);
	}
	size_t Avail() const { return (size_t)(w_.load(std::memory_order_acquire) - r_.load(std::memory_order_acquire)); }
	size_t Read(float *dst, size_t n) {
		uint64_t r = r_.load(std::memory_order_relaxed);
		uint64_t w = w_.load(std::memory_order_acquire);
		size_t avail = (size_t)(w - r);
		if (n > avail)
			n = avail;
		for (size_t i = 0; i < n; ++i)
			dst[i] = buf_[(r + i) & mask_];
		r_.store(r + n, std::memory_order_release);
		return n;
	}
	void Skip(size_t n) {
		uint64_t r = r_.load(std::memory_order_relaxed);
		uint64_t w = w_.load(std::memory_order_acquire);
		size_t avail = (size_t)(w - r);
		if (n > avail)
			n = avail;
		r_.store(r + n, std::memory_order_release);
	}

private:
	std::vector<float> buf_;
	size_t mask_;
	std::atomic<uint64_t> w_{0}, r_{0};
};

// ------------------------------------------------------------------ activation
class ActivateHandler : public Microsoft::WRL::RuntimeClass<Microsoft::WRL::RuntimeClassFlags<Microsoft::WRL::ClassicCom>,
							    Microsoft::WRL::FtmBase,
							    IActivateAudioInterfaceCompletionHandler> {
public:
	ActivateHandler() { done_ = CreateEventW(nullptr, TRUE, FALSE, nullptr); }
	~ActivateHandler() override {
		if (done_)
			CloseHandle(done_);
	}
	STDMETHOD(ActivateCompleted)(IActivateAudioInterfaceAsyncOperation *op) override {
		HRESULT ahr = E_FAIL;
		ComPtr<IUnknown> unk;
		HRESULT hr = op->GetActivateResult(&ahr, &unk);
		result_ = SUCCEEDED(hr) ? ahr : hr;
		if (SUCCEEDED(result_))
			unk.As(&client_);
		SetEvent(done_);
		return S_OK;
	}
	bool Wait(DWORD ms) const { return WaitForSingleObject(done_, ms) == WAIT_OBJECT_0; }
	HRESULT result() const { return result_; }
	ComPtr<IAudioClient> client() const { return client_; }

private:
	HANDLE done_ = nullptr;
	HRESULT result_ = E_PENDING;
	ComPtr<IAudioClient> client_;
};

HRESULT ActivateProcessLoopback(DWORD pid, ComPtr<IAudioClient> &out) {
	AUDIOCLIENT_ACTIVATION_PARAMS params{};
	params.ActivationType = AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK;
	params.ProcessLoopbackParams.TargetProcessId = pid;
	params.ProcessLoopbackParams.ProcessLoopbackMode = PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE;
	PROPVARIANT pv{};
	pv.vt = VT_BLOB;
	pv.blob.cbSize = sizeof params;
	pv.blob.pBlobData = reinterpret_cast<BYTE *>(&params);
	auto handler = Microsoft::WRL::Make<ActivateHandler>();
	ComPtr<IActivateAudioInterfaceAsyncOperation> op;
	HRESULT hr = ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, __uuidof(IAudioClient), &pv,
						 handler.Get(), &op);
	if (FAILED(hr))
		return hr;
	if (!handler->Wait(5000))
		return HRESULT_FROM_WIN32(WAIT_TIMEOUT);
	if (FAILED(handler->result()))
		return handler->result();
	out = handler->client();
	return out ? S_OK : E_NOINTERFACE;
}

std::wstring DefaultCaptureId() {
	ComPtr<IMMDeviceEnumerator> en;
	if (FAILED(CoCreateInstance(__uuidof(MMDeviceEnumerator), nullptr, CLSCTX_ALL, IID_PPV_ARGS(&en))))
		return L"";
	ComPtr<IMMDevice> d;
	if (FAILED(en->GetDefaultAudioEndpoint(eCapture, eConsole, &d)))
		return L"";
	LPWSTR id = nullptr;
	std::wstring out;
	if (SUCCEEDED(d->GetId(&id)) && id) {
		out = id;
		CoTaskMemFree(id);
	}
	return out;
}

HRESULT ActivateMic(const std::wstring &dev_id, ComPtr<IAudioClient> &out) {
	ComPtr<IMMDeviceEnumerator> en;
	HRESULT hr = CoCreateInstance(__uuidof(MMDeviceEnumerator), nullptr, CLSCTX_ALL, IID_PPV_ARGS(&en));
	if (FAILED(hr))
		return hr;
	ComPtr<IMMDevice> d;
	hr = en->GetDevice(dev_id.c_str(), &d);
	if (FAILED(hr))
		return hr;
	return d->Activate(__uuidof(IAudioClient), CLSCTX_ALL, nullptr, reinterpret_cast<void **>(out.GetAddressOf()));
}

// ------------------------------------------------------------------ Capture
// One WASAPI stream (a process-tree loopback, or a mic endpoint) running on its own
// native thread, delivering 48 kHz float32 stereo into a lock-free ring.
struct Capture {
	std::string label;
	DWORD pid = 0;
	std::wstring dev;  // mic only (resolved endpoint id)
	bool mic = false;

	Ring ring{1u << 18};  // 262144 samples ~ 2.7 s
	std::thread th;
	std::atomic<bool> stop{false};
	std::atomic<int> state{0};  // 0 starting, 1 ok, 2 failed
	std::atomic<long> hr{0};
	std::atomic<uint64_t> last_pkt_ms{0};
	std::atomic<float> peak{0.f};
	bool primed = false;  // mixer thread only

	void Start() {
		last_pkt_ms = NowMs();
		th = std::thread([this] { Run(); });
	}
	void Stop() {
		stop = true;
		if (th.joinable())
			th.join();
	}
	~Capture() { Stop(); }

	void Fail(HRESULT h) {
		hr = (long)h;
		state = 2;
	}

	void Run() {
		HRESULT cohr = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
		DWORD task = 0;
		HANDLE mm = AvSetMmThreadCharacteristicsW(L"Pro Audio", &task);
		RunInner();
		if (mm)
			AvRevertMmThreadCharacteristics(mm);
		if (SUCCEEDED(cohr))
			CoUninitialize();
	}

	void RunInner() {
		ComPtr<IAudioClient> client;
		HRESULT h = mic ? ActivateMic(dev, client) : ActivateProcessLoopback(pid, client);
		if (FAILED(h)) {
			Fail(h);
			return;
		}
		WAVEFORMATEX fmt{};
		fmt.wFormatTag = WAVE_FORMAT_IEEE_FLOAT;
		fmt.nChannels = kCh;
		fmt.nSamplesPerSec = kRate;
		fmt.wBitsPerSample = 32;
		fmt.nBlockAlign = fmt.nChannels * fmt.wBitsPerSample / 8;
		fmt.nAvgBytesPerSec = fmt.nSamplesPerSec * fmt.nBlockAlign;

		DWORD flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM |
			      AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
		if (!mic)
			flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
		h = client->Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 200 * 10000, 0, &fmt, nullptr);
		if (FAILED(h)) {
			Fail(h);
			return;
		}
		HANDLE evt = CreateEventW(nullptr, FALSE, FALSE, nullptr);
		h = client->SetEventHandle(evt);
		ComPtr<IAudioCaptureClient> cap;
		if (SUCCEEDED(h))
			h = client->GetService(IID_PPV_ARGS(&cap));
		if (SUCCEEDED(h))
			h = client->Start();
		if (FAILED(h)) {
			Fail(h);
			CloseHandle(evt);
			return;
		}
		state = 1;
		std::vector<float> zeros;
		while (!stop) {
			DWORD w = WaitForSingleObject(evt, 100);
			if (w == WAIT_TIMEOUT)
				continue;  // process loopback sends nothing during silence
			if (w != WAIT_OBJECT_0)
				break;
			bool bad = false;
			for (;;) {
				UINT32 next = 0;
				HRESULT r = cap->GetNextPacketSize(&next);
				if (FAILED(r)) {
					Fail(r);
					bad = true;
					break;
				}
				if (next == 0)
					break;
				BYTE *data = nullptr;
				UINT32 frames = 0;
				DWORD fl = 0;
				r = cap->GetBuffer(&data, &frames, &fl, nullptr, nullptr);
				if (FAILED(r)) {
					Fail(r);
					bad = true;
					break;
				}
				const size_t n = (size_t)frames * kCh;
				if (fl & AUDCLNT_BUFFERFLAGS_SILENT) {
					ring.WriteZeros(n);
				} else {
					const float *s = reinterpret_cast<const float *>(data);
					float pk = peak.load(std::memory_order_relaxed);
					for (size_t i = 0; i < n; ++i)
						pk = std::max(pk, fabsf(s[i]));
					peak.store(pk, std::memory_order_relaxed);
					ring.Write(s, n);
				}
				last_pkt_ms.store(NowMs(), std::memory_order_relaxed);
				cap->ReleaseBuffer(frames);
			}
			if (bad)
				break;
		}
		client->Stop();
		CloseHandle(evt);
	}

	// Mixer thread: add exactly `frames` frames of this capture into `mix` (interleaved).
	// A small jitter buffer (20 ms) avoids crackle from 10 ms packet jitter; silence
	// (no packets) simply contributes nothing.
	void Pull(float *mix, size_t frames, uint64_t now_ms) {
		const size_t n = frames * kCh;
		const size_t prime = 960 * kCh;     // 20 ms
		const size_t max_lat = 4800 * kCh;  // 100 ms
		const size_t target = 1920 * kCh;   // 40 ms
		float tmp[kTickFrames * kCh];
		size_t avail = ring.Avail();
		if (avail > max_lat) {
			ring.Skip(avail - target);  // bound latency after a stall
			avail = target;
		}
		if (!primed) {
			if (avail >= prime) {
				primed = true;
			} else {
				uint64_t last = last_pkt_ms.load(std::memory_order_relaxed);
				if (avail > 0 && now_ms >= last && now_ms - last > 40) {
					size_t got = ring.Read(tmp, n);  // flush the tail of a finished sound
					for (size_t i = 0; i < got; ++i)
						mix[i] += tmp[i];
				}
				return;
			}
		}
		size_t got = ring.Read(tmp, n);
		for (size_t i = 0; i < got; ++i)
			mix[i] += tmp[i];
		if (got < n)
			primed = false;  // underrun: re-prime
	}
};

using CapList = std::vector<std::shared_ptr<Capture>>;

// ------------------------------------------------------------------ config
struct Config {
	std::wstring game_exe;
	DWORD game_pid = 0;
	std::vector<std::wstring> discord_exes{L"discord.exe", L"discordptb.exe", L"discordcanary.exe",
					       L"discorddevelopment.exe"};
	std::vector<std::wstring> exclude_exes{L"obs64.exe", L"obs32.exe",  L"mpc-hc64.exe", L"mpc-hc.exe",
					       L"mpc-be64.exe", L"smc.exe", L"clipvault.exe", L"audiodg.exe"};
	std::wstring mic = L"default";  // "default", "off", or endpoint id
	DWORD smc_pid = 0;
	float gain[4] = {1, 1, 1, 1};
	bool mute[4] = {false, false, false, false};
	bool other_enabled = true;
};

std::vector<std::wstring> SplitBar(const std::wstring &s) {
	std::vector<std::wstring> v;
	size_t st = 0;
	while (st <= s.size()) {
		size_t e = s.find(L'|', st);
		if (e == std::wstring::npos)
			e = s.size();
		std::wstring t = Lower(s.substr(st, e - st));
		if (!t.empty())
			v.push_back(t);
		st = e + 1;
	}
	return v;
}

bool LoadConfig(const std::wstring &path, Config &c) {
	HANDLE h = CreateFileW(path.c_str(), GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr,
			       OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
	if (h == INVALID_HANDLE_VALUE)
		return false;
	std::string data;
	char buf[4096];
	DWORD got = 0;
	while (ReadFile(h, buf, sizeof buf, &got, nullptr) && got)
		data.append(buf, got);
	CloseHandle(h);
	Config n;
	size_t pos = 0;
	while (pos < data.size()) {
		size_t e = data.find('\n', pos);
		if (e == std::string::npos)
			e = data.size();
		std::string line = data.substr(pos, e - pos);
		pos = e + 1;
		while (!line.empty() && (line.back() == '\r' || line.back() == ' '))
			line.pop_back();
		size_t eq = line.find('=');
		if (eq == std::string::npos)
			continue;
		std::string k = line.substr(0, eq), v = line.substr(eq + 1);
		std::wstring wv = Utf8ToW(v);
		if (k == "game_exe")
			n.game_exe = Lower(wv);
		else if (k == "game_pid")
			n.game_pid = (DWORD)strtoul(v.c_str(), nullptr, 10);
		else if (k == "smc_pid")
			n.smc_pid = (DWORD)strtoul(v.c_str(), nullptr, 10);
		else if (k == "mic")
			n.mic = wv;
		else if (k == "other_enabled")
			n.other_enabled = v != "0";
		else if (k == "discord_exes") {
			auto l = SplitBar(wv);
			if (!l.empty())
				n.discord_exes = l;
		} else if (k == "exclude_exes") {
			for (auto &x : SplitBar(wv))
				n.exclude_exes.push_back(x);
		} else if (k.size() == 5 && k.compare(0, 4, "gain") == 0 && k[4] >= '1' && k[4] <= '4')
			n.gain[k[4] - '1'] = std::max(0.f, std::min(4.f, (float)atof(v.c_str())));
		else if (k.size() == 5 && k.compare(0, 4, "mute") == 0 && k[4] >= '1' && k[4] <= '4')
			n.mute[k[4] - '1'] = v == "1";
	}
	c = n;
	return true;
}

// ------------------------------------------------------------------ process table
struct ProcInfo {
	DWORD ppid = 0;
	std::wstring exe;  // lower-case
};
using ProcMap = std::unordered_map<DWORD, ProcInfo>;

ProcMap SnapshotProcesses() {
	ProcMap m;
	HANDLE s = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
	if (s == INVALID_HANDLE_VALUE)
		return m;
	PROCESSENTRY32W e{};
	e.dwSize = sizeof e;
	if (Process32FirstW(s, &e)) {
		do {
			m[e.th32ProcessID] = {e.th32ParentProcessID, Lower(e.szExeFile)};
		} while (Process32NextW(s, &e));
	}
	CloseHandle(s);
	return m;
}

struct SessionInfo {
	DWORD pid;
	AudioSessionState state;
};

// All non-expired, non-system audio sessions on all active render endpoints.
std::vector<SessionInfo> EnumSessions() {
	std::vector<SessionInfo> out;
	ComPtr<IMMDeviceEnumerator> en;
	if (FAILED(CoCreateInstance(__uuidof(MMDeviceEnumerator), nullptr, CLSCTX_ALL, IID_PPV_ARGS(&en))))
		return out;
	ComPtr<IMMDeviceCollection> devs;
	if (FAILED(en->EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE, &devs)))
		return out;
	UINT nd = 0;
	devs->GetCount(&nd);
	for (UINT d = 0; d < nd; ++d) {
		ComPtr<IMMDevice> dev;
		if (FAILED(devs->Item(d, &dev)))
			continue;
		ComPtr<IAudioSessionManager2> mgr;
		if (FAILED(dev->Activate(__uuidof(IAudioSessionManager2), CLSCTX_ALL, nullptr,
					 reinterpret_cast<void **>(mgr.GetAddressOf()))))
			continue;
		ComPtr<IAudioSessionEnumerator> ses;
		if (FAILED(mgr->GetSessionEnumerator(&ses)))
			continue;
		int ns = 0;
		ses->GetCount(&ns);
		for (int i = 0; i < ns; ++i) {
			ComPtr<IAudioSessionControl> ctl;
			ComPtr<IAudioSessionControl2> c2;
			if (FAILED(ses->GetSession(i, &ctl)) || FAILED(ctl.As(&c2)))
				continue;
			if (c2->IsSystemSoundsSession() == S_OK)
				continue;  // system sounds have no capturable process
			DWORD pid = 0;
			c2->GetProcessId(&pid);
			AudioSessionState st{};
			ctl->GetState(&st);
			if (pid == 0 || st == AudioSessionStateExpired)
				continue;
			out.push_back({pid, st});
		}
	}
	return out;
}

// ------------------------------------------------------------------ discovery
struct Desired {
	std::string key;
	std::string label;
	DWORD pid = 0;
	std::wstring dev;
	bool mic = false;
};

struct Plan {
	std::vector<Desired> track[4];
	std::vector<std::string> skipped;  // human-readable: apps that cannot be captured safely
	std::string game_note;
	std::unordered_set<DWORD> not_other;  // the game, Discord and what contains them: never on Track 4
};

// topmost ancestor with the same exe (groups all Chrome/Electron processes)
DWORD RootSameExe(const ProcMap &pm, DWORD pid) {
	auto it = pm.find(pid);
	if (it == pm.end())
		return pid;
	const std::wstring &exe = it->second.exe;
	DWORD cur = pid;
	for (int depth = 0; depth < 64; ++depth) {
		auto c = pm.find(cur);
		if (c == pm.end())
			break;
		DWORD par = c->second.ppid;
		auto p = pm.find(par);
		if (par == 0 || par == cur || p == pm.end() || p->second.exe != exe)
			break;
		cur = par;
	}
	return cur;
}

void AddTree(const std::unordered_multimap<DWORD, DWORD> &children, DWORD root, std::unordered_set<DWORD> &out) {
	std::vector<DWORD> st{root};
	while (!st.empty()) {
		DWORD p = st.back();
		st.pop_back();
		if (!out.insert(p).second)
			continue;
		auto r = children.equal_range(p);
		for (auto i = r.first; i != r.second; ++i)
			st.push_back(i->second);
	}
}

void AddAncestors(const ProcMap &pm, DWORD pid, std::unordered_set<DWORD> &out) {
	DWORD cur = pid;
	for (int d = 0; d < 64; ++d) {
		auto it = pm.find(cur);
		if (it == pm.end())
			break;
		DWORD par = it->second.ppid;
		if (par == 0 || par == cur || !pm.count(par))
			break;
		out.insert(par);
		cur = par;
	}
}

bool IsAncestor(const ProcMap &pm, DWORD anc, DWORD pid) {
	DWORD cur = pid;
	for (int d = 0; d < 64; ++d) {
		auto it = pm.find(cur);
		if (it == pm.end())
			return false;
		DWORD par = it->second.ppid;
		if (par == anc)
			return true;
		if (par == 0 || par == cur)
			return false;
		cur = par;
	}
	return false;
}

std::string Narrow(const std::wstring &w) { return WToUtf8(w); }

Plan BuildPlan(const Config &cfg, const ProcMap &pm, const std::vector<SessionInfo> &sessions,
	       const std::wstring &mic_id) {
	Plan plan;
	std::unordered_multimap<DWORD, DWORD> children;
	for (auto &kv : pm)
		children.emplace(kv.second.ppid, kv.first);

	auto roots_for_exes = [&](const std::vector<std::wstring> &exes) {
		std::set<DWORD> roots;
		for (auto &kv : pm)
			for (auto &e : exes)
				if (kv.second.exe == e)
					roots.insert(RootSameExe(pm, kv.first));
		return roots;
	};

	// Track 1: game roots
	std::set<DWORD> game_roots;
	if (cfg.game_pid && pm.count(cfg.game_pid))
		game_roots.insert(cfg.game_pid);
	else if (!cfg.game_exe.empty())
		game_roots = roots_for_exes({cfg.game_exe});
	if (game_roots.empty())
		plan.game_note = cfg.game_exe.empty() ? "no game selected" : "game not running";
	// Track 2: discord roots
	std::set<DWORD> disc_roots = roots_for_exes(cfg.discord_exes);

	std::unordered_set<DWORD> excluded;  // pids that must never appear in Track 4
	std::unordered_set<DWORD> unsafe;    // ancestors of excluded pids: their tree would contain excluded audio
	auto add_excl_root = [&](DWORD r) {
		AddTree(children, r, excluded);
		AddAncestors(pm, r, unsafe);
	};
	for (DWORD r : game_roots)
		add_excl_root(r);
	for (DWORD r : disc_roots)
		add_excl_root(r);
	if (cfg.smc_pid && pm.count(cfg.smc_pid))
		add_excl_root(cfg.smc_pid);
	add_excl_root(GetCurrentProcessId());
	for (auto &kv : pm)
		for (auto &e : cfg.exclude_exes)
			if (kv.second.exe == e)
				add_excl_root(kv.first);

	int gi = 0;
	for (DWORD r : game_roots) {
		if (gi++ >= 3)
			break;
		Desired d;
		d.key = "p:" + std::to_string(r);
		d.label = Narrow(pm.at(r).exe);
		d.pid = r;
		plan.track[0].push_back(d);
	}
	for (DWORD r : disc_roots) {
		Desired d;
		d.key = "p:" + std::to_string(r);
		d.label = Narrow(pm.at(r).exe);
		d.pid = r;
		plan.track[1].push_back(d);
	}

	// Track 3: mic
	if (!mic_id.empty()) {
		Desired d;
		d.key = "m:" + WToUtf8(mic_id);
		d.label = "microphone";
		d.mic = true;
		d.dev = mic_id;
		plan.track[2].push_back(d);
	}

	plan.not_other = excluded;
	plan.not_other.insert(unsafe.begin(), unsafe.end());

	// Track 4: residual applications, one include-tree capture per process group
	if (cfg.other_enabled) {
		std::set<DWORD> cand;
		std::set<std::string> skipped_seen;
		for (auto &s : sessions) {
			auto it = pm.find(s.pid);
			if (it == pm.end() || excluded.count(s.pid))
				continue;
			if (unsafe.count(s.pid)) {
				std::string n = Narrow(it->second.exe);
				if (skipped_seen.insert(n).second)
					plan.skipped.push_back(n + ": its process tree contains the game/Discord/SMC, cannot isolate");
				continue;
			}
			// climb same-exe chain while still safe
			DWORD best = s.pid, cur = s.pid;
			for (int d = 0; d < 64; ++d) {
				auto c = pm.find(cur);
				if (c == pm.end())
					break;
				DWORD par = c->second.ppid;
				auto p = pm.find(par);
				if (par == 0 || par == cur || p == pm.end() || p->second.exe != c->second.exe ||
				    unsafe.count(par) || excluded.count(par))
					break;
				best = cur = par;
			}
			cand.insert(best);
		}
		// drop candidates already covered by a candidate ancestor (its tree includes them)
		std::vector<DWORD> kept;
		for (DWORD c : cand) {
			bool covered = false;
			for (DWORD o : cand)
				if (o != c && IsAncestor(pm, o, c)) {
					covered = true;
					break;
				}
			if (!covered)
				kept.push_back(c);
		}
		std::sort(kept.begin(), kept.end());
		for (size_t i = 0; i < kept.size() && i < kMaxOtherCaptures; ++i) {
			Desired d;
			d.key = "p:" + std::to_string(kept[i]);
			d.label = Narrow(pm.at(kept[i]).exe);
			d.pid = kept[i];
			plan.track[3].push_back(d);
		}
		if (kept.size() > kMaxOtherCaptures)
			plan.skipped.push_back("more than 16 audio apps: extra apps are not captured");
	}
	return plan;
}

// ------------------------------------------------------------------ engine
struct Entry {
	std::shared_ptr<Capture> cap;
	Desired d;
	uint64_t last_desired_ms = 0;
	uint64_t retry_after_ms = 0;
	long last_hr = 0;
	int fail_count = 0;
};

const char *kTrackName[4] = {"Game", "Discord", "Mic", "Other"};

struct Engine {
	std::wstring dir;
	std::thread sup, mix;
	std::atomic<bool> stop{false};

	std::shared_ptr<const CapList> lists[4];
	std::atomic<float> gain[4];
	std::atomic<bool> mute[4];
	std::atomic<float> track_peak[4];
	std::map<std::string, Entry> entries[4];  // supervisor thread only

	bool os_ok = false;
	DWORD build = 0;
	std::wstring cfg_path, status_path;

	Engine(const std::wstring &d) : dir(d) {
		for (int i = 0; i < 4; ++i) {
			gain[i] = 1.f;
			mute[i] = false;
			track_peak[i] = 0.f;
			lists[i] = std::make_shared<const CapList>();
		}
		cfg_path = dir + L"\\config.ini";
		status_path = dir + L"\\status.json";
	}

	void Start() {
		build = WindowsBuild();
		os_ok = build >= kMinBuild;
		CreateDirectoryW(dir.c_str(), nullptr);
		blog(LOG_INFO, "[smc-audio] %s starting, windows build %lu, process loopback %s", kVersion, (unsigned long)build,
		     os_ok ? "supported" : "UNSUPPORTED");
		mix = std::thread([this] { MixLoop(); });
		sup = std::thread([this] { SuperviseLoop(); });
	}
	void Shutdown() {
		stop = true;
		if (sup.joinable())
			sup.join();
		if (mix.joinable())
			mix.join();
		for (auto &e : entries)
			for (auto &kv : e)
				if (kv.second.cap)
					kv.second.cap->Stop();
	}

	void Publish(int t) {
		auto l = std::make_shared<CapList>();
		for (auto &kv : entries[t])
			if (kv.second.cap && kv.second.cap->state.load() == 1)
				l->push_back(kv.second.cap);
		std::atomic_store(&lists[t], std::shared_ptr<const CapList>(l));
	}

	// ---- supervisor ------------------------------------------------
	void Reconcile(int t, const std::vector<Desired> &want, uint64_t now, uint64_t grace_ms,
		       const std::unordered_set<DWORD> *banned = nullptr) {
		for (auto &d : want) {
			Entry &e = entries[t][d.key];
			e.d = d;
			e.last_desired_ms = now;
			if (e.cap && e.cap->state.load() == 2) {
				e.last_hr = e.cap->hr.load();
				e.fail_count++;
				blog(LOG_WARNING, "[smc-audio] track %d capture '%s' pid %lu failed hr=0x%08lX", t + 1,
				     d.label.c_str(), (unsigned long)d.pid, (unsigned long)e.last_hr);
				e.cap->Stop();
				e.cap.reset();
				e.retry_after_ms = now + std::min<uint64_t>(30000, 2000ull * e.fail_count);
			}
			if (!e.cap && now >= e.retry_after_ms) {
				if (!os_ok && !d.mic) {
					e.last_hr = (long)E_NOTIMPL;
					continue;  // UNSUPPORTED: report, never fake success
				}
				auto c = std::make_shared<Capture>();
				c->label = d.label;
				c->pid = d.pid;
				c->mic = d.mic;
				c->dev = d.dev;
				c->Start();
				e.cap = c;
			}
		}
		CapList gone;
		for (auto it = entries[t].begin(); it != entries[t].end();) {
			bool wanted = false;
			for (auto &d : want)
				if (d.key == it->first) {
					wanted = true;
					break;
				}
			// A program that turned out to be the game has its own track now and must not stay on both.
			bool moved = banned && banned->count(it->second.d.pid);
			if (!wanted && (moved || (now >= it->second.last_desired_ms && now - it->second.last_desired_ms > grace_ms))) {
				if (it->second.cap)
					gone.push_back(it->second.cap);
				it = entries[t].erase(it);
			} else
				++it;
		}
		Publish(t);  // first: stopping takes a moment, and nobody may hear them meanwhile
		for (auto &c : gone)
			c->Stop();
	}

	void WriteStatus(const Config &cfg, const Plan &plan) {
		uint64_t now = NowMs();
		std::string j = "{\"engine\":\"";
		j += kVersion;
		j += "\",\"os_build\":" + std::to_string(build);
		j += std::string(",\"process_loopback\":") + (os_ok ? "true" : "false");
		j += ",\"updated_ms\":" + std::to_string(now);
		j += ",\"game_exe\":\"" + JsonEsc(WToUtf8(cfg.game_exe)) + "\"";
		j += ",\"tracks\":[";
		for (int t = 0; t < 4; ++t) {
			std::string state;
			int ok = 0, failed = 0, starting = 0;
			long worst_hr = 0;
			std::string srcs;
			for (auto &kv : entries[t]) {
				Entry &e = kv.second;
				std::string st = "waiting";
				long hr = e.last_hr;
				uint64_t age = 0;
				if (e.cap) {
					int s = e.cap->state.load();
					hr = e.cap->hr.load();
					uint64_t last = e.cap->last_pkt_ms.load(std::memory_order_relaxed);
					age = now >= last ? now - last : 0;
					if (s == 1) {
						st = "ok";
						ok++;
					} else if (s == 2) {
						st = "failed";
						failed++;
					} else {
						starting++;
					}
				} else if (e.fail_count > 0 || e.last_hr) {
					st = "failed";
					failed++;
				}
				if (hr)
					worst_hr = hr;
				if (!srcs.empty())
					srcs += ",";
				srcs += "{\"label\":\"" + JsonEsc(e.d.label) + "\",\"pid\":" + std::to_string(e.d.pid) +
					",\"state\":\"" + st + "\",\"hr\":" + std::to_string((unsigned long)(uint32_t)hr) +
					",\"packet_age_ms\":" + std::to_string(age) + "}";
			}
			bool want_any = !plan.track[t].empty();
			if (t == 2) {
				if (cfg.mic == L"off")
					state = "DISABLED";
				else if (!want_any)
					state = "WAITING_FOR_SOURCE";  // no capture device
				else if (ok)
					state = "OK";
				else if (failed)
					state = "FAILED";
				else
					state = "WAITING_FOR_SOURCE";
			} else if (!os_ok) {
				state = "UNSUPPORTED";
			} else if (t == 3) {
				if (!cfg.other_enabled)
					state = "DISABLED";
				else if (failed && !ok && !starting)
					state = "FAILED";
				else
					state = "OK";  // zero apps playing is a valid, healthy state
			} else {
				if (!want_any)
					state = "WAITING_FOR_SOURCE";
				else if (ok)
					state = "OK";
				else if (failed)
					state = "FAILED";
				else
					state = "WAITING_FOR_SOURCE";
			}
			float pk = track_peak[t].exchange(0.f);
			double db = pk > 1e-6f ? 20.0 * log10((double)pk) : -120.0;
			char nb[64];
			snprintf(nb, sizeof nb, "%.1f", db);
			if (t)
				j += ",";
			j += "{\"track\":" + std::to_string(t + 1) + ",\"name\":\"" + kTrackName[t] + "\",\"state\":\"" + state +
			     "\",\"level_db\":" + nb + ",\"hr\":" + std::to_string((unsigned long)(uint32_t)worst_hr) +
			     ",\"sources\":[" + srcs + "]}";
		}
		j += "],\"skipped\":[";
		for (size_t i = 0; i < plan.skipped.size(); ++i) {
			if (i)
				j += ",";
			j += "\"" + JsonEsc(plan.skipped[i]) + "\"";
		}
		j += "],\"game_note\":\"" + JsonEsc(plan.game_note) + "\"}";

		std::wstring tmp = status_path + L".tmp";
		HANDLE h = CreateFileW(tmp.c_str(), GENERIC_WRITE, FILE_SHARE_READ, nullptr, CREATE_ALWAYS,
				       FILE_ATTRIBUTE_NORMAL, nullptr);
		if (h == INVALID_HANDLE_VALUE)
			return;
		DWORD wr = 0;
		WriteFile(h, j.data(), (DWORD)j.size(), &wr, nullptr);
		CloseHandle(h);
		MoveFileExW(tmp.c_str(), status_path.c_str(), MOVEFILE_REPLACE_EXISTING);
	}

	void SuperviseLoop() {
		CoInitializeEx(nullptr, COINIT_MULTITHREADED);
		Config cfg;
		FILETIME last_ft{};
		uint64_t last_status = 0, last_mic_check = 0;
		std::wstring mic_id;
		std::wstring mic_setting_seen = L"\x01";
		bool mic_fallback = false, mic_fallback_prev = false;
		while (!stop) {
			uint64_t now = NowMs();
			WIN32_FILE_ATTRIBUTE_DATA fa{};
			if (GetFileAttributesExW(cfg_path.c_str(), GetFileExInfoStandard, &fa) &&
			    CompareFileTime(&fa.ftLastWriteTime, &last_ft) != 0) {
				if (LoadConfig(cfg_path, cfg)) {
					last_ft = fa.ftLastWriteTime;
					for (int i = 0; i < 4; ++i) {
						gain[i] = cfg.gain[i];
						mute[i] = cfg.mute[i];
					}
				}
			}
			// microphone endpoint: follow default-device changes and unplug/replug
			bool mic_dirty = false;
			if (now - last_mic_check > 1000 || cfg.mic != mic_setting_seen) {
				if (cfg.mic != mic_setting_seen)
					mic_fallback = false;  // new setting: try it again
				last_mic_check = now;
				mic_setting_seen = cfg.mic;
				mic_dirty = true;
			}
			if (mic_dirty || mic_fallback != mic_fallback_prev) {
				mic_fallback_prev = mic_fallback;
				if (cfg.mic == L"off")
					mic_id.clear();
				else if (cfg.mic.empty() || cfg.mic == L"default" || mic_fallback)
					mic_id = DefaultCaptureId();  // follows default-device changes
				else
					mic_id = cfg.mic;
			}
			ProcMap pm = SnapshotProcesses();
			auto sessions = EnumSessions();
			Plan plan = BuildPlan(cfg, pm, sessions, mic_id);
			std::unordered_set<DWORD> in_other;
			for (const auto &d : plan.track[3])
				in_other.insert(d.pid);
			Reconcile(0, plan.track[0], now, plan.track[0].empty() ? 1500 : 0, &in_other);
			Reconcile(1, plan.track[1], now, 1500, &in_other);
			Reconcile(2, plan.track[2], now, 500);
			if (!mic_fallback && cfg.mic != L"default" && cfg.mic != L"off" && !cfg.mic.empty())
				for (auto &kv : entries[2])
					if (kv.second.fail_count >= 2) {
						blog(LOG_WARNING, "[smc-audio] selected microphone failed twice, using the default microphone");
						mic_fallback = true;
					}
			// The sound changes tracks without a gap: it leaves the last one once the new one is heard.
			bool heard = std::atomic_load(&lists[0])->size() >= plan.track[0].size() &&
				     std::atomic_load(&lists[1])->size() >= plan.track[1].size();
			Reconcile(3, plan.track[3], now, 5000, heard ? &plan.not_other : nullptr);
			if (now - last_status >= 500) {
				last_status = now;
				WriteStatus(cfg, plan);
			}
			for (int i = 0; i < 4 && !stop; ++i)
				Sleep(50);
		}
		CoUninitialize();
	}

	// ---- mixer: one native thread, 10 ms cadence, feeds all four OBS sources ---
	void MixLoop();
};

// ------------------------------------------------------------------ OBS glue
struct TrackSource {
	obs_source_t *source = nullptr;
	int track = 1;
};

std::mutex g_src_mx;
obs_source_t *g_src[4] = {nullptr, nullptr, nullptr, nullptr};
std::mutex g_eng_mx;
std::unique_ptr<Engine> g_engine;
int g_refs = 0;

void Engine::MixLoop() {
	DWORD task = 0;
	HANDLE mm = AvSetMmThreadCharacteristicsW(L"Pro Audio", &task);
	HANDLE timer = CreateWaitableTimerExW(nullptr, nullptr, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS);
	bool hires = timer != nullptr;
	if (!timer) {
		timer = CreateWaitableTimerW(nullptr, FALSE, nullptr);
		timeBeginPeriod(1);
	}
	const uint64_t tick_ns = 10000000ULL;
	uint64_t next = os_gettime_ns();
	float mixbuf[4][kTickFrames * kCh];
	float prev_gain[4] = {1, 1, 1, 1};
	float L[kTickFrames], R[kTickFrames];

	while (!stop) {
		uint64_t now = os_gettime_ns();
		if (now < next) {
			LARGE_INTEGER due;
			due.QuadPart = -(LONGLONG)((next - now) / 100);
			SetWaitableTimer(timer, &due, 0, nullptr, nullptr, FALSE);
			WaitForSingleObject(timer, 50);
			continue;
		}
		if (now - next > 200000000ULL)
			next = now;  // long stall: resync instead of bursting
		const uint64_t ts = next;
		next += tick_ns;
		const uint64_t now_ms = NowMs();

		for (int t = 0; t < 4; ++t) {
			float *m = mixbuf[t];
			std::fill(m, m + kTickFrames * kCh, 0.f);
			auto list = std::atomic_load(&lists[t]);
			for (auto &c : *list)
				c->Pull(m, kTickFrames, now_ms);
			float g = mute[t].load() ? 0.f : gain[t].load();
			float g0 = prev_gain[t];
			float pk = 0.f;
			for (size_t i = 0; i < kTickFrames; ++i) {
				float gi = g0 + (g - g0) * (float)(i + 1) / (float)kTickFrames;
				float l = SoftClip(m[2 * i] * gi), r = SoftClip(m[2 * i + 1] * gi);
				m[2 * i] = l;
				m[2 * i + 1] = r;
				pk = std::max(pk, std::max(fabsf(l), fabsf(r)));
			}
			prev_gain[t] = g;
			float old = track_peak[t].load(std::memory_order_relaxed);
			if (pk > old)
				track_peak[t].store(pk, std::memory_order_relaxed);
		}

		std::lock_guard<std::mutex> lk(g_src_mx);
		for (int t = 0; t < 4; ++t) {
			if (!g_src[t])
				continue;
			for (size_t i = 0; i < kTickFrames; ++i) {
				L[i] = mixbuf[t][2 * i];
				R[i] = mixbuf[t][2 * i + 1];
			}
			obs_source_audio a = {};
			a.data[0] = reinterpret_cast<const uint8_t *>(L);
			a.data[1] = reinterpret_cast<const uint8_t *>(R);
			a.frames = (uint32_t)kTickFrames;
			a.speakers = SPEAKERS_STEREO;
			a.format = AUDIO_FORMAT_FLOAT_PLANAR;
			a.samples_per_sec = kRate;
			a.timestamp = ts;  // continuous 10 ms grid, also during silence
			obs_source_output_audio(g_src[t], &a);
		}
	}
	if (!hires)
		timeEndPeriod(1);
	CloseHandle(timer);
	if (mm)
		AvRevertMmThreadCharacteristics(mm);
}

void RegisterTrack(TrackSource *ts) {
	std::lock_guard<std::mutex> lk(g_src_mx);
	g_src[ts->track - 1] = ts->source;
}
void UnregisterTrack(TrackSource *ts) {
	std::lock_guard<std::mutex> lk(g_src_mx);
	if (g_src[ts->track - 1] == ts->source)
		g_src[ts->track - 1] = nullptr;
}

const char *track_get_name(void *) { return "SMC Audio Track"; }

void track_defaults(obs_data_t *s) {
	obs_data_set_default_int(s, "track", 1);
	obs_data_set_default_string(s, "control_dir", "");
}

obs_properties_t *track_properties(void *) {
	obs_properties_t *p = obs_properties_create();
	obs_properties_add_int(p, "track", "Track (1=Game, 2=Discord, 3=Mic, 4=Other)", 1, 4, 1);
	obs_properties_add_text(p, "control_dir", "Control folder", OBS_TEXT_DEFAULT);
	return p;
}

int ReadTrack(obs_data_t *s) {
	int t = (int)obs_data_get_int(s, "track");
	return t < 1 ? 1 : (t > 4 ? 4 : t);
}

void *track_create(obs_data_t *settings, obs_source_t *source) {
	auto *ts = new TrackSource;
	ts->source = source;
	ts->track = ReadTrack(settings);
	std::string cd = obs_data_get_string(settings, "control_dir");
	{
		std::lock_guard<std::mutex> lk(g_eng_mx);
		if (!g_engine) {
			if (cd.empty())
				blog(LOG_WARNING, "[smc-audio] source created without control_dir");
			g_engine = std::make_unique<Engine>(Utf8ToW(cd));
			g_engine->Start();
		}
		++g_refs;
	}
	RegisterTrack(ts);
	return ts;
}

void track_update(void *data, obs_data_t *settings) {
	auto *ts = static_cast<TrackSource *>(data);
	int nt = ReadTrack(settings);
	if (nt != ts->track) {
		UnregisterTrack(ts);
		ts->track = nt;
		RegisterTrack(ts);
	}
}

void track_destroy(void *data) {
	auto *ts = static_cast<TrackSource *>(data);
	UnregisterTrack(ts);
	{
		std::lock_guard<std::mutex> lk(g_eng_mx);
		if (--g_refs <= 0) {
			g_refs = 0;
			if (g_engine) {
				g_engine->Shutdown();
				g_engine.reset();
			}
		}
	}
	delete ts;
}

}  // namespace

bool obs_module_load(void) {
	obs_source_info info = {};
	info.id = "smc_audio_track";
	info.type = OBS_SOURCE_TYPE_INPUT;
	info.output_flags = OBS_SOURCE_AUDIO;
	info.get_name = track_get_name;
	info.create = track_create;
	info.destroy = track_destroy;
	info.update = track_update;
	info.get_defaults = track_defaults;
	info.get_properties = track_properties;
	obs_register_source(&info);
	blog(LOG_INFO, "[smc-audio] module loaded (%s)", kVersion);
	return true;
}

void obs_module_unload(void) {
	std::lock_guard<std::mutex> lk(g_eng_mx);
	if (g_engine) {
		g_engine->Shutdown();
		g_engine.reset();
	}
}

MODULE_EXPORT const char *obs_module_description(void)
{
	return "SMC 4-track native application audio isolation";
}
