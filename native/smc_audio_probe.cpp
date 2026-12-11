// smc_audio_probe.cpp  -  Stage 2 prototype for the SMC 4-track audio engine.
//
//   smc_audio_probe os
//   smc_audio_probe list
//   smc_audio_probe capture <pid> <seconds> <out.wav>
//
// Captures the audio of a process TREE with WASAPI Process Loopback
// (ActivateAudioInterfaceAsync + PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE)
// as 48 kHz / stereo / float32 and writes a WAV. Prints packet and level stats
// so you can verify that silence is reported as silence and not as success.
//
// Requires Windows 10 build 20348+ (Windows 11 / Server 2022). Build with CMake
// (see CMakeLists.txt) using Visual Studio 2022 and a recent Windows SDK.

#define NOMINMAX
#include <windows.h>
#include <audioclient.h>
#include <audioclientactivationparams.h>
#include <audiopolicy.h>
#include <mmdeviceapi.h>
#include <wrl/client.h>
#include <wrl/implements.h>

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <string>
#include <vector>

using Microsoft::WRL::ComPtr;

static constexpr DWORD kMinBuild = 20348;
static constexpr UINT32 kRate = 48000;
static constexpr UINT16 kChannels = 2;

// ---------------------------------------------------------------- helpers
static bool GetWindowsBuild(DWORD& build) {
    using RtlGetVersionFn = LONG(WINAPI*)(OSVERSIONINFOW*);
    HMODULE nt = GetModuleHandleW(L"ntdll.dll");
    if (!nt) return false;
    auto fn = reinterpret_cast<RtlGetVersionFn>(GetProcAddress(nt, "RtlGetVersion"));
    if (!fn) return false;
    OSVERSIONINFOW vi{};
    vi.dwOSVersionInfoSize = sizeof(vi);
    if (fn(&vi) != 0) return false;
    build = vi.dwBuildNumber;
    return true;
}

static std::wstring ProcessImagePath(DWORD pid) {
    HANDLE h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
    if (!h) return L"<access denied / exited>";
    wchar_t buf[MAX_PATH * 2];
    DWORD len = static_cast<DWORD>(std::size(buf));
    std::wstring out = QueryFullProcessImageNameW(h, 0, buf, &len) ? std::wstring(buf, len) : L"<unknown>";
    CloseHandle(h);
    return out;
}

static std::wstring BaseName(const std::wstring& path) {
    size_t p = path.find_last_of(L"\\/");
    return p == std::wstring::npos ? path : path.substr(p + 1);
}

static void Fail(const char* what, HRESULT hr) {
    std::fprintf(stderr, "[FAIL] %s (hr=0x%08lX)\n", what, static_cast<unsigned long>(hr));
}

// ---------------------------------------------------------------- list sessions
static int CmdList() {
    ComPtr<IMMDeviceEnumerator> en;
    HRESULT hr = CoCreateInstance(__uuidof(MMDeviceEnumerator), nullptr, CLSCTX_ALL, IID_PPV_ARGS(&en));
    if (FAILED(hr)) { Fail("MMDeviceEnumerator", hr); return 1; }
    ComPtr<IMMDeviceCollection> devs;
    hr = en->EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE, &devs);
    if (FAILED(hr)) { Fail("EnumAudioEndpoints", hr); return 1; }
    UINT nd = 0;
    devs->GetCount(&nd);
    std::printf("%u active render endpoint(s)\n", nd);
    for (UINT d = 0; d < nd; ++d) {
        ComPtr<IMMDevice> dev;
        if (FAILED(devs->Item(d, &dev))) continue;
        ComPtr<IAudioSessionManager2> mgr;
        if (FAILED(dev->Activate(__uuidof(IAudioSessionManager2), CLSCTX_ALL, nullptr,
                                 reinterpret_cast<void**>(mgr.GetAddressOf())))) continue;
        ComPtr<IAudioSessionEnumerator> ses;
        if (FAILED(mgr->GetSessionEnumerator(&ses))) continue;
        int ns = 0;
        ses->GetCount(&ns);
        std::printf("\n-- endpoint %u: %d session(s)\n", d, ns);
        for (int i = 0; i < ns; ++i) {
            ComPtr<IAudioSessionControl> ctl;
            if (FAILED(ses->GetSession(i, &ctl))) continue;
            ComPtr<IAudioSessionControl2> c2;
            if (FAILED(ctl.As(&c2))) continue;
            DWORD pid = 0;
            c2->GetProcessId(&pid);
            AudioSessionState st{};
            ctl->GetState(&st);
            const bool sys = c2->IsSystemSoundsSession() == S_OK;
            const char* s = st == AudioSessionStateActive ? "ACTIVE" : st == AudioSessionStateInactive ? "inactive" : "expired";
            std::wstring img = sys ? L"<system sounds>" : ProcessImagePath(pid);
            std::wprintf(L"  pid=%-6lu %-9hs %ls\n", pid, s, img.c_str());
        }
    }
    return 0;
}

// ---------------------------------------------------------------- activation
class ActivateHandler
    : public Microsoft::WRL::RuntimeClass<Microsoft::WRL::RuntimeClassFlags<Microsoft::WRL::ClassicCom>,
                                          Microsoft::WRL::FtmBase, IActivateAudioInterfaceCompletionHandler> {
public:
    ActivateHandler() { done_ = CreateEventW(nullptr, TRUE, FALSE, nullptr); }
    ~ActivateHandler() override { if (done_) CloseHandle(done_); }

    STDMETHOD(ActivateCompleted)(IActivateAudioInterfaceAsyncOperation* op) override {
        HRESULT activate_hr = E_FAIL;
        ComPtr<IUnknown> unk;
        HRESULT hr = op->GetActivateResult(&activate_hr, &unk);
        result_ = SUCCEEDED(hr) ? activate_hr : hr;
        if (SUCCEEDED(result_)) unk.As(&client_);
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

static HRESULT ActivateProcessLoopback(DWORD pid, ComPtr<IAudioClient>& out) {
    AUDIOCLIENT_ACTIVATION_PARAMS params{};
    params.ActivationType = AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK;
    params.ProcessLoopbackParams.TargetProcessId = pid;
    params.ProcessLoopbackParams.ProcessLoopbackMode = PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE;

    PROPVARIANT pv{};
    pv.vt = VT_BLOB;
    pv.blob.cbSize = sizeof(params);
    pv.blob.pBlobData = reinterpret_cast<BYTE*>(&params);

    auto handler = Microsoft::WRL::Make<ActivateHandler>();
    ComPtr<IActivateAudioInterfaceAsyncOperation> op;
    HRESULT hr = ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, __uuidof(IAudioClient), &pv,
                                             handler.Get(), &op);
    if (FAILED(hr)) return hr;
    if (!handler->Wait(5000)) return HRESULT_FROM_WIN32(WAIT_TIMEOUT);
    if (FAILED(handler->result())) return handler->result();
    out = handler->client();
    return out ? S_OK : E_NOINTERFACE;
}

// ---------------------------------------------------------------- wav
static void WriteWavFloat(const char* path, const std::vector<float>& samples) {
    FILE* f = nullptr;
    if (fopen_s(&f, path, "wb") != 0 || !f) { std::fprintf(stderr, "cannot open %s\n", path); return; }
    const uint32_t data_bytes = static_cast<uint32_t>(samples.size() * sizeof(float));
    const uint32_t riff = 36 + data_bytes;
    const uint16_t fmt_tag = 3;  // IEEE float
    const uint32_t fmt_size = 16, rate = kRate;
    const uint16_t ch = kChannels, bits = 32, align = ch * bits / 8;
    const uint32_t byte_rate = rate * align;
    std::fwrite("RIFF", 1, 4, f); std::fwrite(&riff, 4, 1, f); std::fwrite("WAVEfmt ", 1, 8, f);
    std::fwrite(&fmt_size, 4, 1, f); std::fwrite(&fmt_tag, 2, 1, f); std::fwrite(&ch, 2, 1, f);
    std::fwrite(&rate, 4, 1, f); std::fwrite(&byte_rate, 4, 1, f); std::fwrite(&align, 2, 1, f);
    std::fwrite(&bits, 2, 1, f); std::fwrite("data", 1, 4, f); std::fwrite(&data_bytes, 4, 1, f);
    std::fwrite(samples.data(), sizeof(float), samples.size(), f);
    std::fclose(f);
}

// ---------------------------------------------------------------- capture
static int CmdCapture(DWORD pid, int seconds, const char* out_path) {
    DWORD build = 0;
    if (!GetWindowsBuild(build) || build < kMinBuild) {
        std::fprintf(stderr, "[UNSUPPORTED] Process loopback needs Windows build >= %lu (this is %lu)\n",
                     static_cast<unsigned long>(kMinBuild), static_cast<unsigned long>(build));
        return 2;
    }
    std::wprintf(L"Target pid %lu: %ls\n", pid, ProcessImagePath(pid).c_str());

    ComPtr<IAudioClient> client;
    HRESULT hr = ActivateProcessLoopback(pid, client);
    if (FAILED(hr)) { Fail("ActivateAudioInterfaceAsync (process loopback)", hr); return 1; }

    WAVEFORMATEX fmt{};
    fmt.wFormatTag = WAVE_FORMAT_IEEE_FLOAT;
    fmt.nChannels = kChannels;
    fmt.nSamplesPerSec = kRate;
    fmt.wBitsPerSample = 32;
    fmt.nBlockAlign = fmt.nChannels * fmt.wBitsPerSample / 8;
    fmt.nAvgBytesPerSec = fmt.nSamplesPerSec * fmt.nBlockAlign;

    HANDLE evt = CreateEventW(nullptr, FALSE, FALSE, nullptr);
    hr = client->Initialize(AUDCLNT_SHAREMODE_SHARED,
                            AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                            200 * 10000 /*200 ms in 100ns units*/, 0, &fmt, nullptr);
    if (FAILED(hr)) { Fail("IAudioClient::Initialize (48k float32 stereo)", hr); return 1; }
    hr = client->SetEventHandle(evt);
    if (FAILED(hr)) { Fail("SetEventHandle", hr); return 1; }
    ComPtr<IAudioCaptureClient> cap;
    hr = client->GetService(IID_PPV_ARGS(&cap));
    if (FAILED(hr)) { Fail("GetService(IAudioCaptureClient)", hr); return 1; }
    hr = client->Start();
    if (FAILED(hr)) { Fail("Start", hr); return 1; }

    std::vector<float> pcm;
    pcm.reserve(static_cast<size_t>(seconds) * kRate * kChannels);
    uint64_t packets = 0, silent_packets = 0, discont = 0, frames_total = 0;
    float peak = 0.0f;
    double sumsq = 0.0;
    const ULONGLONG t_end = GetTickCount64() + static_cast<ULONGLONG>(seconds) * 1000ULL;

    while (GetTickCount64() < t_end) {
        DWORD w = WaitForSingleObject(evt, 100);
        if (w == WAIT_TIMEOUT) continue;  // loopback sends nothing during silence; this is normal
        if (w != WAIT_OBJECT_0) break;
        for (;;) {
            UINT32 next = 0;
            if (FAILED(cap->GetNextPacketSize(&next)) || next == 0) break;
            BYTE* data = nullptr;
            UINT32 frames = 0;
            DWORD flags = 0;
            if (FAILED(cap->GetBuffer(&data, &frames, &flags, nullptr, nullptr))) break;
            ++packets;
            frames_total += frames;
            const size_t n = static_cast<size_t>(frames) * kChannels;
            if (flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY) ++discont;
            if (flags & AUDCLNT_BUFFERFLAGS_SILENT) {
                ++silent_packets;
                pcm.insert(pcm.end(), n, 0.0f);
            } else {
                const float* s = reinterpret_cast<const float*>(data);
                for (size_t i = 0; i < n; ++i) {
                    peak = std::max(peak, std::fabs(s[i]));
                    sumsq += static_cast<double>(s[i]) * s[i];
                }
                pcm.insert(pcm.end(), s, s + n);
            }
            cap->ReleaseBuffer(frames);
        }
    }
    client->Stop();
    CloseHandle(evt);

    const double rms = frames_total ? std::sqrt(sumsq / (static_cast<double>(frames_total) * kChannels)) : 0.0;
    std::printf("\npackets=%llu silent_flagged=%llu discontinuities=%llu frames=%llu (%.2fs of audio)\n",
                static_cast<unsigned long long>(packets), static_cast<unsigned long long>(silent_packets),
                static_cast<unsigned long long>(discont), static_cast<unsigned long long>(frames_total),
                static_cast<double>(frames_total) / kRate);
    std::printf("peak=%.4f rms=%.4f\n", peak, rms);
    if (packets == 0)
        std::printf("RESULT: WAITING_FOR_SOURCE (no packets; target silent or not rendering)\n");
    else if (peak < 1e-5f)
        std::printf("RESULT: captured but silent\n");
    else
        std::printf("RESULT: OK, audio captured\n");
    WriteWavFloat(out_path, pcm);
    std::printf("Wrote %s\n", out_path);
    return 0;
}

// ---------------------------------------------------------------- main
int wmain(int argc, wchar_t** argv) {
    HRESULT hr = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
    if (FAILED(hr)) { Fail("CoInitializeEx", hr); return 1; }
    int rc = 1;
    if (argc >= 2 && std::wstring(argv[1]) == L"os") {
        DWORD b = 0;
        GetWindowsBuild(b);
        std::printf("Windows build %lu, process loopback %s\n", static_cast<unsigned long>(b),
                    b >= kMinBuild ? "SUPPORTED" : "NOT SUPPORTED");
        rc = 0;
    } else if (argc >= 2 && std::wstring(argv[1]) == L"list") {
        rc = CmdList();
    } else if (argc >= 5 && std::wstring(argv[1]) == L"capture") {
        char out[MAX_PATH];
        WideCharToMultiByte(CP_ACP, 0, argv[4], -1, out, MAX_PATH, nullptr, nullptr);
        rc = CmdCapture(static_cast<DWORD>(_wtoi(argv[2])), std::max(1, _wtoi(argv[3])), out);
    } else {
        std::printf("usage:\n  smc_audio_probe os\n  smc_audio_probe list\n  smc_audio_probe capture <pid> <seconds> <out.wav>\n");
    }
    CoUninitialize();
    return rc;
}
