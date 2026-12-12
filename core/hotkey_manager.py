"""Zero-overhead native Win32 RegisterHotKey manager (no WH_KEYBOARD_LL hook lag)."""

from __future__ import annotations

import ctypes
import ctypes.wintypes as wt
import threading
import time
from typing import Callable

_user32 = ctypes.windll.user32
_kernel32 = ctypes.windll.kernel32
try:
    _user32.GetAsyncKeyState.argtypes = [ctypes.c_int]
    _user32.GetAsyncKeyState.restype = ctypes.c_short
except Exception:
    pass

WM_HOTKEY = 0x0312
WM_QUIT = 0x0012

MOD_ALT = 0x0001
MOD_CONTROL = 0x0002
MOD_SHIFT = 0x0004
MOD_WIN = 0x0008
MOD_NOREPEAT = 0x4000
_MOUSE_VKS = (0x04, 0x05, 0x06)

_SPECIAL_VK = {
    "backspace": 0x08,
    "tab": 0x09,
    "enter": 0x0D,
    "return": 0x0D,
    "pause": 0x13,
    "capslock": 0x14,
    "esc": 0x1B,
    "escape": 0x1B,
    "space": 0x20,
    "page up": 0x21,
    "page down": 0x22,
    "end": 0x23,
    "home": 0x24,
    "left": 0x25,
    "up": 0x26,
    "right": 0x27,
    "down": 0x28,
    "printscreen": 0x2C,
    "insert": 0x2D,
    "delete": 0x2E,
    "scrolllock": 0x91,
    # mouse buttons (middle / side "back" / side "forward"): RegisterHotKey cannot take them,
    # so they are watched by the polling thread instead
    "mouse3": 0x04,
    "mouse4": 0x05,
    "mouse5": 0x06,
    ";": 0xBA,
    "=": 0xBB,
    ",": 0xBC,
    "-": 0xBD,
    ".": 0xBE,
    "/": 0xBF,
    "`": 0xC0,
    "[": 0xDB,
    "\\": 0xDC,
    "]": 0xDD,
    "'": 0xDE,
    "num*": 0x6A,
    "num+": 0x6B,
    "num-": 0x6D,
    "num.": 0x6E,
    "num/": 0x6F,
    **{f"num{i}": 0x60 + i for i in range(10)},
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
        self._fb_stop = threading.Event()
        self._fb_thread: threading.Thread | None = None
        self._fallback_bindings: list[tuple[int, int, Callable[[], None]]] = []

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
        self._fb_stop.clear()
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
        self._fb_stop.set()
        if self._tid:
            try:
                _user32.PostThreadMessageW(self._tid, WM_QUIT, 0, 0)
            except Exception:
                pass
        if self._thread and self._thread.is_alive():
            self._thread.join(timeout=0.15)
        if self._fb_thread and self._fb_thread.is_alive():
            self._fb_thread.join(timeout=0.15)
        self._thread = None
        self._fb_thread = None
        self._tid = 0

    def _fallback_loop(self) -> None:
        fb = list(self._fallback_bindings)
        # A key still held from recording the shortcut is not a press: wait until it is released.
        held = {vk for _mods, vk, _cb in fb if _user32.GetAsyncKeyState(vk) & 0x8000}
        prev_hit: set[int] = set()
        while not self._fb_stop.is_set() and fb:
            ctrl = bool(_user32.GetAsyncKeyState(0x11) & 0x8000)
            alt = bool(_user32.GetAsyncKeyState(0x12) & 0x8000)
            shift = bool(_user32.GetAsyncKeyState(0x10) & 0x8000)
            win = bool((_user32.GetAsyncKeyState(0x5B) & 0x8000) or (_user32.GetAsyncKeyState(0x5C) & 0x8000))
            for idx, (mods, vk, cb) in enumerate(fb):
                mods_ok = (
                    (bool(mods & MOD_CONTROL) == ctrl)
                    and (bool(mods & MOD_ALT) == alt)
                    and (bool(mods & MOD_SHIFT) == shift)
                    and (bool(mods & MOD_WIN) == win)
                )
                key_down = bool(_user32.GetAsyncKeyState(vk) & 0x8000)
                if not key_down:
                    held.discard(vk)
                if mods_ok and key_down and vk not in held:
                    if idx not in prev_hit:
                        prev_hit.add(idx)
                        try:
                            cb()
                        except Exception:
                            pass
                else:
                    prev_hit.discard(idx)
            time.sleep(0.035)

    def _loop(self) -> None:
        self._tid = int(_kernel32.GetCurrentThreadId())
        callbacks: dict[int, Callable[[], None]] = {}
        failed_fb: list[tuple[int, int, Callable[[], None]]] = []
        for hk_id, mods, vk, cb in self._bindings:
            if vk in _MOUSE_VKS:
                failed_fb.append((mods, vk, cb))
            elif _user32.RegisterHotKey(None, hk_id, mods, vk):
                callbacks[hk_id] = cb
            else:
                failed_fb.append((mods, vk, cb))

        self._fallback_bindings = failed_fb
        if failed_fb:
            self._fb_thread = threading.Thread(target=self._fallback_loop, daemon=True, name="FallbackHotkeys")
            self._fb_thread.start()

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
