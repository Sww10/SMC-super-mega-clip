"""Real-time multi-track FFmpeg PCM audio mixer using Win32 waveOutOpen."""

from __future__ import annotations

import ctypes
import ctypes.wintypes as wt
import subprocess
import threading
import time
from pathlib import Path

import imageio_ffmpeg
import numpy as np

_winmm = ctypes.windll.winmm
WHDR_DONE = 0x00000001
WAVE_MAPPER = 0xFFFFFFFF


class _WAVEFORMATEX(ctypes.Structure):
    _fields_ = [
        ("wFormatTag", wt.WORD),
        ("nChannels", wt.WORD),
        ("nSamplesPerSec", wt.DWORD),
        ("nAvgBytesPerSec", wt.DWORD),
        ("nBlockAlign", wt.WORD),
        ("wBitsPerSample", wt.WORD),
        ("cbSize", wt.WORD),
    ]


class _WAVEHDR(ctypes.Structure):
    _fields_ = [
        ("lpData", ctypes.c_void_p),
        ("dwBufferLength", wt.DWORD),
        ("dwBytesRecorded", wt.DWORD),
        ("dwUser", ctypes.c_size_t),
        ("dwFlags", wt.DWORD),
        ("dwLoops", wt.DWORD),
        ("lpNext", ctypes.c_void_p),
        ("reserved", ctypes.c_size_t),
    ]


class LiveAudioMixer:
    """Streams N audio tracks from a video clip in real time with per-track gain/mute."""

    SAMPLE_RATE = 48000
    CHANNELS = 2
    FRAMES_PER_CHUNK = 2400  # 50 ms
    CHUNK_BYTES = FRAMES_PER_CHUNK * CHANNELS * 2

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._gains: list[float] = []
        self._regions: dict[int, list[tuple[float, float, float]]] = {}
        self._master_vol: float = 0.85
        self._master_muted: bool = False

        self._stop_event = threading.Event()
        self._thread: threading.Thread | None = None
        self._procs: list[subprocess.Popen] = []
        self.is_running = False
        self.failed = False

    def set_gains(self, gains: list[float]) -> None:
        with self._lock:
            self._gains = [max(0.0, min(2.5, float(g))) for g in gains]

    def set_track_regions(self, regions: dict[int, list[tuple[float, float, float]]]) -> None:
        """Set per-track timed gain/mute intervals {track_idx: [(start_s, end_s, mult), ...]}."""
        with self._lock:
            self._regions = {
                int(k): [(float(s), float(e), float(v)) for s, e, v in vals]
                for k, vals in (regions or {}).items()
            }

    def set_master(self, vol_0_to_1: float, muted: bool) -> None:
        with self._lock:
            self._master_vol = max(0.0, min(1.0, float(vol_0_to_1)))
            self._master_muted = bool(muted)

    def start(self, clip_path: Path, num_tracks: int, start_sec: float = 0.0) -> None:
        self.stop()
        if num_tracks <= 0 or not clip_path.is_file():
            return

        with self._lock:
            if len(self._gains) != num_tracks:
                self._gains = [1.0] * num_tracks

        self._stop_event.clear()
        self.failed = False
        self.is_running = True
        self._thread = threading.Thread(
            target=self._run_mixer,
            args=(clip_path, num_tracks, max(0.0, float(start_sec))),
            daemon=True,
            name="LiveAudioMixer",
        )
        self._thread.start()

    def stop(self) -> None:
        self.is_running = False
        self._stop_event.set()
        self._kill_procs()
        t = self._thread
        if t and t.is_alive() and threading.current_thread() != t:
            t.join(timeout=0.8)
        self._thread = None

    def _kill_procs(self) -> None:
        procs = list(self._procs)
        self._procs.clear()
        for p in procs:
            try:
                if p.stdout:
                    p.stdout.close()
            except Exception:
                pass
            try:
                if p.poll() is None:
                    p.terminate()
            except Exception:
                pass
        for p in procs:
            try:
                if p.poll() is None:
                    p.wait(timeout=0.35)
            except Exception:
                try:
                    p.kill()
                    p.wait(timeout=0.2)
                except Exception:
                    pass

    def _run_mixer(self, clip_path: Path, num_tracks: int, start_sec: float) -> None:
        ffmpeg_exe = imageio_ffmpeg.get_ffmpeg_exe()
        procs: list[subprocess.Popen] = []
        for idx in range(num_tracks):
            cmd = [
                ffmpeg_exe,
                "-nostdin",
                "-v",
                "quiet",
                "-ss",
                f"{start_sec:.3f}",
                "-i",
                str(clip_path),
                "-vn",
                "-sn",
                "-dn",
                "-map",
                f"0:a:{idx}",
                "-f",
                "s16le",
                "-ac",
                str(self.CHANNELS),
                "-ar",
                str(self.SAMPLE_RATE),
                "pipe:1",
            ]
            p = subprocess.Popen(
                cmd,
                stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL,
                bufsize=self.CHUNK_BYTES * 4,
                creationflags=subprocess.CREATE_NO_WINDOW,
            )
            procs.append(p)
        self._procs = procs

        wfx = _WAVEFORMATEX(
            1,
            self.CHANNELS,
            self.SAMPLE_RATE,
            self.SAMPLE_RATE * self.CHANNELS * 2,
            self.CHANNELS * 2,
            16,
            0,
        )
        h_wave = wt.HANDLE()
        if _winmm.waveOutOpen(ctypes.byref(h_wave), WAVE_MAPPER, ctypes.byref(wfx), 0, 0, 0) != 0:
            self._kill_procs()
            self.failed = True
            self.is_running = False
            return

        num_bufs = 4
        raw_bufs = [ctypes.create_string_buffer(self.CHUNK_BYTES) for _ in range(num_bufs)]
        hdrs = [_WAVEHDR() for _ in range(num_bufs)]
        for i in range(num_bufs):
            hdrs[i].lpData = ctypes.addressof(raw_bufs[i])
            hdrs[i].dwBufferLength = self.CHUNK_BYTES
            _winmm.waveOutPrepareHeader(h_wave, ctypes.byref(hdrs[i]), ctypes.sizeof(_WAVEHDR))
            # Mark as available initially
            hdrs[i].dwFlags |= WHDR_DONE

        slot = 0
        chunk_idx = 0
        chunk_sec = self.FRAMES_PER_CHUNK / float(self.SAMPLE_RATE)
        try:
            while not self._stop_event.is_set():
                # Wait until current ring slot finishes playback
                while not (hdrs[slot].dwFlags & WHDR_DONE):
                    if self._stop_event.is_set():
                        break
                    time.sleep(0.005)
                if self._stop_event.is_set():
                    break

                cur_sec = start_sec + chunk_idx * chunk_sec
                # Read 50ms PCM from each track pipe
                with self._lock:
                    gains = list(self._gains)
                    regions = {k: list(v) for k, v in self._regions.items()}
                    master = 0.0 if self._master_muted else self._master_vol

                acc = np.zeros(self.FRAMES_PER_CHUNK * self.CHANNELS, dtype=np.float32)
                any_data = False
                for t_idx, proc in enumerate(procs):
                    if proc.stdout is None:
                        continue
                    data = proc.stdout.read(self.CHUNK_BYTES)
                    if not data:
                        continue
                    any_data = True
                    arr = np.frombuffer(data, dtype=np.int16)
                    g = gains[t_idx] if t_idx < len(gains) else 1.0
                    for rs, re_, rvol in regions.get(t_idx, ()):
                        if rs <= cur_sec <= re_:
                            g *= rvol
                    if g > 0.001 and master > 0.001:
                        if len(arr) < len(acc):
                            acc[: len(arr)] += arr.astype(np.float32) * (g * master)
                        else:
                            acc += arr[: len(acc)].astype(np.float32) * (g * master)

                if not any_data:
                    if chunk_idx == 0 and not self._stop_event.is_set():
                        self.failed = True  # nothing decodable at all
                    break

                out_bytes = np.clip(acc, -32768.0, 32767.0).astype(np.int16).tobytes()
                ctypes.memmove(raw_bufs[slot], out_bytes, len(out_bytes))
                hdrs[slot].dwFlags &= ~WHDR_DONE
                _winmm.waveOutWrite(h_wave, ctypes.byref(hdrs[slot]), ctypes.sizeof(_WAVEHDR))
                slot = (slot + 1) % num_bufs
                chunk_idx += 1
        finally:
            try:
                _winmm.waveOutReset(h_wave)
                for i in range(num_bufs):
                    _winmm.waveOutUnprepareHeader(h_wave, ctypes.byref(hdrs[i]), ctypes.sizeof(_WAVEHDR))
                _winmm.waveOutClose(h_wave)
            except Exception:
                pass
            self._kill_procs()
            self.is_running = False
