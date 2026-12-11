"""Microphone gate: record the mic only while a push-to-talk key is held.

Only the OBS input "Mic/Aux" is muted/unmuted (Track 3). Game, Discord and Other
apps are never touched. When the mode goes back to "always", the mute we added is
removed again, so the user's own manual mute choice is never overridden.
"""

from __future__ import annotations

import ctypes
import threading
import time
from typing import Callable

from core.hotkey_manager import MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN, parse_hotkey

_u32 = ctypes.windll.user32
try:
    _u32.GetAsyncKeyState.argtypes = [ctypes.c_int]
    _u32.GetAsyncKeyState.restype = ctypes.c_short
except Exception:
    pass

MIC_INPUT = "Mic/Aux"


def hotkey_is_down(hotkey: str) -> bool:
    """True while the whole key combination (modifiers + key) is physically held."""
    parsed = parse_hotkey(hotkey or "")
    if not parsed:
        return False
    mods, vk = parsed
    if not (_u32.GetAsyncKeyState(vk) & 0x8000):
        return False
    need = [
        (MOD_CONTROL, 0x11),
        (MOD_ALT, 0x12),
        (MOD_SHIFT, 0x10),
    ]
    for flag, mvk in need:
        if (mods & flag) and not (_u32.GetAsyncKeyState(mvk) & 0x8000):
            return False
    if (mods & MOD_WIN) and not (
        (_u32.GetAsyncKeyState(0x5B) & 0x8000) or (_u32.GetAsyncKeyState(0x5C) & 0x8000)
    ):
        return False
    return True


class MicGate:
    def __init__(self, obs, get_mode: Callable[[], str], get_key: Callable[[], str]) -> None:
        self.obs = obs
        self._get_mode = get_mode
        self._get_key = get_key
        self._stop = threading.Event()
        self._thread: threading.Thread | None = None
        self._we_muted = False
        self._applied: bool | None = None  # last mute value we sent to OBS
        self.talking = False

    def start(self) -> None:
        if self._thread and self._thread.is_alive():
            return
        self._stop.clear()
        self._thread = threading.Thread(target=self._loop, daemon=True, name="MicGate")
        self._thread.start()

    def stop(self, restore: bool = True) -> None:
        self._stop.set()
        if restore and self._we_muted:
            try:
                self.obs.set_input_mute(MIC_INPUT, False)
            except Exception:
                pass
            self._we_muted = False

    def _loop(self) -> None:
        while not self._stop.is_set():
            time.sleep(0.025)
            try:
                connected = bool(self.obs.status.connected)
            except Exception:
                connected = False
            if not connected:
                self._applied = None
                continue
            mode = self._get_mode()
            key = (self._get_key() or "").strip()
            if mode == "ptt" and key:
                held = hotkey_is_down(key)
                self.talking = held
                want = not held
                if self._applied is not want:
                    self.obs.set_input_mute(MIC_INPUT, want)
                    self._applied = want
                    self._we_muted = True
            else:
                self.talking = True
                if self._we_muted:
                    self.obs.set_input_mute(MIC_INPUT, False)
                    self._we_muted = False
                    self._applied = False
