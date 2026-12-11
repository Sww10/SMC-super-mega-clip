"""Small reusable UI helpers: hover tooltips."""

from __future__ import annotations

import tkinter as tk

from ui.themes import get_theme as _P


class _Tip:
    def __init__(self, widget, text: str, delay: int = 450) -> None:
        self.widget = widget
        self.text = text
        self.delay = delay
        self._job = None
        self._win = None
        for ev in ("<Enter>",):
            widget.bind(ev, self._schedule, add="+")
        for ev in ("<Leave>", "<ButtonPress>", "<Destroy>"):
            widget.bind(ev, self._hide, add="+")

    def _schedule(self, _e=None) -> None:
        self._cancel()
        self._job = self.widget.after(self.delay, self._show)

    def _cancel(self) -> None:
        if self._job is not None:
            try:
                self.widget.after_cancel(self._job)
            except Exception:
                pass
            self._job = None

    def _show(self) -> None:
        self._job = None
        if self._win is not None or not self.text:
            return
        try:
            x = self.widget.winfo_rootx() + 4
            y = self.widget.winfo_rooty() + self.widget.winfo_height() + 6
            win = tk.Toplevel(self.widget)
            win.wm_overrideredirect(True)
            win.attributes("-topmost", True)
            tk.Label(
                win, text=self.text, justify="left", bg=_P()["bg_elevated"], fg=_P()["text_primary"],
                font=("Segoe UI", 9), padx=9, pady=5, bd=1, relief="solid",
                wraplength=260,
            ).pack()
            win.update_idletasks()
            sw = win.winfo_screenwidth()
            x = max(4, min(x, sw - win.winfo_width() - 8))
            win.geometry(f"+{x}+{y}")
            self._win = win
        except Exception:
            self._win = None

    def _hide(self, _e=None) -> None:
        self._cancel()
        if self._win is not None:
            try:
                self._win.destroy()
            except Exception:
                pass
            self._win = None


def attach_tip(widget, text: str) -> None:
    """Show `text` in a small dark bubble when the mouse rests on `widget`."""
    try:
        _Tip(widget, text)
    except Exception:
        pass
