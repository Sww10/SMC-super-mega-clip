"""Ultra-lightweight iOS-inspired UI micro-sounds synthesized locally in WAV format."""

from __future__ import annotations

import math
import struct
import threading
import wave
import winsound
from pathlib import Path

from config import CACHE_DIR

_SOUNDS_DIR = CACHE_DIR / "sounds"
_INITIALIZED = False
_LOCK = threading.Lock()


def _write_wav(path: Path, samples: list[float], sample_rate: int = 44100) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with wave.open(str(path), "w") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(sample_rate)
        frames = bytearray()
        for s in samples:
            v = max(-32767, min(32767, int(round(s * 32767))))
            frames.extend(struct.pack("<h", v))
        wf.writeframes(bytes(frames))


def _synth_sweep(
    dur_ms: float,
    f_start: float,
    f_end: float,
    amp: float = 0.14,
    sample_rate: int = 44100,
) -> list[float]:
    n = max(1, int(sample_rate * (dur_ms / 1000.0)))
    out: list[float] = []
    phase = 0.0
    for i in range(n):
        t = i / n
        freq = f_start + (f_end - f_start) * t
        phase += 2.0 * math.pi * freq / sample_rate
        # Fast smooth attack + exponential tail (iOS taptic pop)
        env = min(1.0, t / 0.08) * math.exp(-5.2 * t)
        out.append(math.sin(phase) * env * amp)
    return out


def _ensure_sounds() -> None:
    global _INITIALIZED
    if _INITIALIZED:
        return
    with _LOCK:
        if _INITIALIZED:
            return
        try:
            _SOUNDS_DIR.mkdir(parents=True, exist_ok=True)
            files = {
                "click": _synth_sweep(22, 1180, 640, amp=0.10),
                "toggle_on": _synth_sweep(38, 560, 920, amp=0.13),
                "toggle_off": _synth_sweep(34, 820, 480, amp=0.12),
                "open": _synth_sweep(42, 460, 740, amp=0.11),
                "close": _synth_sweep(36, 680, 400, amp=0.10),
                "save": _synth_sweep(55, 1046.5, 1046.5, amp=0.12) + _synth_sweep(95, 1568.0, 1568.0, amp=0.13),
            }
            for name, samples in files.items():
                p = _SOUNDS_DIR / f"{name}.wav"
                if not p.is_file():
                    _write_wav(p, samples)
            _INITIALIZED = True
        except Exception:
            pass


def play_ui_sound(kind: str = "click", enabled: bool = True) -> None:
    """Play a subtle non-blocking iOS micro-sound asynchronously."""
    if not enabled:
        return
    _ensure_sounds()
    p = _SOUNDS_DIR / f"{kind}.wav"
    if not p.is_file():
        return
    try:
        winsound.PlaySound(
            str(p),
            winsound.SND_FILENAME | winsound.SND_ASYNC | winsound.SND_NODEFAULT,
        )
    except Exception:
        pass
