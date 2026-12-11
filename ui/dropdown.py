"""Themed dropdown: a pill button that opens a rounded, theme-coloured list (replaces the grey system menu)."""

from __future__ import annotations

import tkinter as tk
from typing import Callable

import customtkinter as ctk

from ui.themes import get_theme as _P, mix as _mix


class ThemedDropdown(ctk.CTkButton):
    """Drop-in for CTkOptionMenu(variable, values, command). The list opens below, or above near the screen bottom."""

    def __init__(
        self,
        master,
        variable: ctk.StringVar,
        values: list[str],
        command: Callable[[str], None] | None = None,
        row_h: int = 34,
        **kw,
    ) -> None:
        self._var = variable
        self._values = [str(v) for v in values]
        self._cmd = command
        self._row_h = row_h
        self._popup: tk.Toplevel | None = None
        self._was_down = False
        kw.setdefault("anchor", "w")
        kw.setdefault("corner_radius", 8)
        kw.setdefault("fg_color", _P()["bg_elevated"])
        kw.setdefault("hover_color", _P()["bg_hover"])
        kw.setdefault("text_color", _P()["text_primary"])
        super().__init__(master, text="", command=self._toggle, **kw)
        self._var.trace_add("write", lambda *_: self._refresh())
        self._refresh()

    def _refresh(self) -> None:
        try:
            ctk.CTkButton.configure(self, text=f"{self._var.get()}   ▾")
        except Exception:
            pass

    def _toggle(self) -> None:
        if self._popup is not None:
            self._close()
        else:
            self._open()

    def _close(self) -> None:
        if self._popup is not None:
            try:
                self._popup.destroy()
            except Exception:
                pass
            self._popup = None

    def _open(self) -> None:
        P = _P()
        current = self._var.get()
        win = tk.Toplevel(self)
        win.withdraw()
        win.overrideredirect(True)
        win.attributes("-topmost", True)
        try:
            win.attributes("-alpha", 0.0)
        except Exception:
            pass
        win.configure(bg=P["border"], padx=1, pady=1)
        card = ctk.CTkFrame(win, fg_color=P["bg_sidebar"], corner_radius=10)
        card.pack(fill="both", expand=True)

        def pick(v: str) -> None:
            self._var.set(v)
            self.after(60, self._close)  # close after the release, so the click never reaches what is below
            if self._cmd:
                try:
                    self._cmd(v)
                except Exception:
                    pass

        for v in self._values:
            sel = v == current
            r = ctk.CTkFrame(card, fg_color=P["accent_soft"] if sel else "transparent", corner_radius=8, height=self._row_h)
            r.pack(fill="x", padx=5, pady=(5 if v == self._values[0] else 1, 5 if v == self._values[-1] else 1))
            r.pack_propagate(False)
            lab = ctk.CTkLabel(
                r, text=v, anchor="w", font=("Segoe UI", 12, "bold" if sel else "normal"),
                text_color=P["accent"] if sel else P["text_primary"],
            )
            lab.pack(side="left", fill="x", expand=True, padx=(12, 4))
            mark = None
            if sel:
                mark = ctk.CTkLabel(r, text="✓", width=20, text_color=P["accent"], font=("Segoe UI", 13, "bold"))
                mark.pack(side="right", padx=(0, 10))
            for w in [r, lab] + ([mark] if mark else []):
                w.bind("<ButtonRelease-1>", lambda _e, x=v: pick(x))
                w.bind("<Enter>", lambda _e, rr=r, s=sel: rr.configure(
                    fg_color=_mix(_P()["accent_soft"], _P()["accent"], 0.18) if s else _P()["bg_hover"]))
                w.bind("<Leave>", lambda _e, rr=r, s=sel: rr.configure(
                    fg_color=_P()["accent_soft"] if s else "transparent"))
                try:
                    w.configure(cursor="hand2")
                except Exception:
                    pass

        win.update_idletasks()
        pw = max(self.winfo_width(), win.winfo_reqwidth())
        ph = win.winfo_reqheight()
        x = self.winfo_rootx()
        below = self.winfo_rooty() + self.winfo_height() + 6
        y = below
        if below + ph > win.winfo_screenheight() - 48:  # no room underneath (e.g. the page bar): open upward
            y = self.winfo_rooty() - ph - 6
        x = max(6, min(x, win.winfo_screenwidth() - pw - 8))
        win.geometry(f"{pw}x{ph}+{x}+{max(6, y)}")
        win.update_idletasks()
        win.deiconify()
        self._popup = win
        try:
            from ui.apple_theme import animate_alpha

            animate_alpha(win, 0.0, 1.0, 100)
        except Exception:
            pass
        win.bind("<Escape>", lambda _e: self._close())
        self._was_down = True
        self._poll_outside()

    def _poll_outside(self) -> None:
        win = self._popup
        if win is None:
            return
        try:
            if not win.winfo_exists():
                self._popup = None
                return
            import ctypes
            from ctypes import wintypes as wt

            u = ctypes.windll.user32
            down = bool(u.GetAsyncKeyState(0x01) & 0x8000) or bool(u.GetAsyncKeyState(0x02) & 0x8000)
            if down and not self._was_down:
                pt = wt.POINT()
                u.GetCursorPos(ctypes.byref(pt))

                def inside(w) -> bool:
                    x, y = w.winfo_rootx(), w.winfo_rooty()
                    return x <= pt.x <= x + w.winfo_width() and y <= pt.y <= y + w.winfo_height()

                if not inside(win) and not inside(self):
                    self._close()
                    return
            self._was_down = down
        except Exception:
            pass
        self.after(50, self._poll_outside)
