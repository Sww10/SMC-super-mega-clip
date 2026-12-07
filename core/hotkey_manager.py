"""Zero-overhead native Win32 RegisterHotKey manager (no WH_KEYBOARD_LL hook lag)."""

from __future__ import annotations

import ctypes
import ctypes.wintypes as wt
import threading
from typing import Callable

_user32 = ctypes.windll.user32
_kernel32 = ctypes.windll.kernel32

WM_HOTKEY = 0x0312
WM_QUIT = 0x0012

MOD_ALT = 0x0001
MOD_CONTROL = 0x0002
MOD_SHIFT = 0x0004
MOD_WIN = 0x0008
MOD_NOREPEAT = 0x4000

_SPECIAL_VK = {
    "space": 0x20,
    "tab": 0x09,
    "enter": 0x0D,
    "esc": 0x1B,
    "escape": 0x1B,
    "insert": 0x2D,
    "delete": 0x2E,
    "home": 0x24,
    "end": 0x23,
    "page up": 0x21,
    "page down": 0x22,
    **{f"f{i}": 0x6F + i for i in range(1, 25)},
}


def parse_hotkey(hotkey_str: str) -> tuple[int, int] | None:
    """Parse 'alt+z', 'ctrl+shift+f10', etc. into (modifiers, vk_code)."""
    parts = [p.strip().lower() for p in hotkey_str.split("+") if p.strip()]
    if not parts:
        return None
    mods = MOD_NOREPEAT
    vk = 0
    for p in parts:
        if p in ("alt", "menu"):
            mods |= MOD_ALT
        elif p in ("ctrl", "control"):
            mods |= MOD_CONTROL
        elif p == "shift":
            mods |= MOD_SHIFT
        elif p in ("win", "windows", "super"):
            mods |= MOD_WIN
        elif p in _SPECIAL_VK:
            vk = _SPECIAL_VK[p]
        elif len(p) == 1 and p.isalnum():
            vk = ord(p.upper())
    if not vk:
        return None
    return mods, vk


class Win32HotkeyManager:
    """Registers global hotkeys cleanly via Win32 RegisterHotKey on a dedicated thread."""

    def __init__(self) -> None:
        self._bindings: list[tuple[int, int, int, Callable[[], None]]] = []
        self._raw_items: list[tuple[str, Callable[[], None]]] = []
        self._thread: threading.Thread | None = None
        self._tid: int = 0
        self._ready = threading.Event()

    def set_hotkeys(self, items: list[tuple[str, Callable[[], None]]]) -> None:
        self._raw_items = list(items)
        self.stop()
        parsed: list[tuple[int, int, int, Callable[[], None]]] = []
        for idx, (hk_str, cb) in enumerate(items, start=1):
            res = parse_hotkey(hk_str)
            if res:
                mods, vk = res
                parsed.append((idx, mods, vk, cb))

        self._bindings = parsed
        if not self._bindings:
            return

        self._ready.clear()
        self._thread = threading.Thread(target=self._loop, daemon=True, name="Win32Hotkeys")
        self._thread.start()
        self._ready.wait(timeout=1.5)

    def pause(self) -> None:
        """Temporarily unregister global hotkeys (used while recording a new keybind)."""
        self.stop()

    def resume(self) -> None:
        """Re-register the saved global hotkeys after recording a keybind."""
        if self._raw_items:
            self.set_hotkeys(self._raw_items)

    def stop(self) -> None:
        if self._tid:
            try:
                _user32.PostThreadMessageW(self._tid, WM_QUIT, 0, 0)
            except Exception:
                pass
        if self._thread and self._thread.is_alive():
            self._thread.join(timeout=1.0)
        self._thread = None
        self._tid = 0

    def _loop(self) -> None:
        self._tid = int(_kernel32.GetCurrentThreadId())
        callbacks: dict[int, Callable[[], None]] = {}
        for hk_id, mods, vk, cb in self._bindings:
            if _user32.RegisterHotKey(None, hk_id, mods, vk):
                callbacks[hk_id] = cb

        self._ready.set()
        msg = wt.MSG()
        while _user32.GetMessageW(ctypes.byref(msg), None, 0, 0) > 0:
            if msg.message == WM_HOTKEY:
                cb = callbacks.get(int(msg.wParam))
                if cb:
                    try:
                        cb()
                    except Exception:
                        pass

        for hk_id in callbacks:
            try:
                _user32.UnregisterHotKey(None, hk_id)
            except Exception:
                pass
