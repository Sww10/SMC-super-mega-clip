"""iPhone Dynamic Island Morphing HUD with spring expansion/contraction, progress bar, and clickable action."""

from __future__ import annotations

import tkinter as tk
from typing import Callable

from ui.apple_theme import ACCENT, BG_SURFACE, TEXT_PRIMARY, TEXT_SECONDARY, animate_value, apply_win11_glass


def mix_hex(a: str, b: str, t: float) -> str:
    try:
        ca = [int(a[i:i + 2], 16) for i in (1, 3, 5)]
        cb = [int(b[i:i + 2], 16) for i in (1, 3, 5)]
        return "#%02X%02X%02X" % tuple(int(round(x + (y - x) * t)) for x, y in zip(ca, cb))
    except Exception:
        return a


class ToastNotification:
    """Floating iPhone Dynamic Island Pill HUD with spring morphing, live progress bar & action."""

    def __init__(self, root: tk.Tk) -> None:
        self.root = root
        self._win: tk.Toplevel | None = None
        self._after_id: str | None = None
        self._sub_lbl: tk.Label | None = None
        self._prog_bg: tk.Canvas | None = None
        self._prog_fill: int | None = None
        self._morph_token: dict = {}
        self._target_w = 320
        self._target_h = 64
        self._accent = ACCENT
        self._bg_col = "#111114"
        self._border_col = "#383844"
        self._text_col = TEXT_PRIMARY
        self._sub_col = TEXT_SECONDARY
        self._btn_text_col = "#0E1703"
        self._anchor_fn = None
        self._pos = (0, 0)

    def apply_palette(self, pal: dict[str, str]) -> None:
        self._accent = pal.get("accent", ACCENT)
        self._bg_col = pal.get("bg_sidebar", "#111114")
        self._border_col = pal.get("border", "#383844")
        self._text_col = pal.get("text_primary", TEXT_PRIMARY)
        self._sub_col = pal.get("text_secondary", TEXT_SECONDARY)
        self._btn_text_col = pal.get("accent_text", "#0E1703")

    def show(
        self,
        title: str,
        subtitle: str = "",
        duration_ms: int = 3600,
        action_text: str = "",
        on_action: Callable[[], None] | None = None,
        progress: float | None = None,
        style: str = "island",
    ) -> None:
        self.root.after(
            0,
            lambda: self._show_on_ui(title, subtitle, duration_ms, action_text, on_action, progress, style),
        )

    def set_progress(self, pct: float, subtitle: str | None = None) -> None:
        """Update an active toast's progress bar (0.0..1.0) without recreating the window."""
        def _upd() -> None:
            if not self._win or not self._win.winfo_exists():
                return
            if self._after_id:
                try:
                    self.root.after_cancel(self._after_id)
                except Exception:
                    pass
                self._after_id = None
            if subtitle is not None and self._sub_lbl is not None:
                self._sub_lbl.configure(text=subtitle)
            if self._prog_bg is not None and self._prog_fill is not None:
                w = max(1, int(self._prog_bg.winfo_width() or 280))
                self._prog_bg.coords(self._prog_fill, 0, 0, int(w * max(0.0, min(1.0, pct))), 4)
            # finished -> dismiss itself; still running -> safety timeout
            self._after_id = self.root.after(2500 if pct >= 1.0 else 90_000, self.hide)

        self.root.after(0, _upd)

    def set_anchor(self, fn: Callable[[int, int], tuple[int, int]] | None) -> None:
        """fn(width, height) -> (x, y) top-left where the toast should sit (centre of the app, etc.)."""
        self._anchor_fn = fn

    def contains_point(self, x: int, y: int) -> bool:
        """True when a screen point lies on the visible toast (so clicking it never counts as 'outside')."""
        win = self._win
        try:
            if not win or not win.winfo_exists():
                return False
            return (
                win.winfo_rootx() <= x <= win.winfo_rootx() + win.winfo_width()
                and win.winfo_rooty() <= y <= win.winfo_rooty() + win.winfo_height()
            )
        except Exception:
            return False

    def _place_xy(self, w: int, h: int) -> tuple[int, int]:
        win = self._win
        try:
            if self._anchor_fn is not None:
                x, y = self._anchor_fn(w, h)
            else:
                raise ValueError
        except Exception:
            sw = win.winfo_screenwidth() if win else 1920
            x, y = sw - w - 24, 24
        try:
            sw, sh = win.winfo_screenwidth(), win.winfo_screenheight()
            x = max(8, min(int(x), sw - w - 8))
            y = max(8, min(int(y), sh - h - 8))
        except Exception:
            pass
        return int(x), int(y)

    def _show_on_ui(
        self,
        title: str,
        subtitle: str,
        duration_ms: int,
        action_text: str,
        on_action: Callable[[], None] | None,
        progress: float | None = None,
        style: str = "island",
    ) -> None:
        """Clean card: accent stripe on the left, centred title + soft subtitle, optional pill action."""
        self._destroy_now()

        win = tk.Toplevel(self.root)
        win.withdraw()
        win.overrideredirect(True)
        win.attributes("-topmost", True)

        bg = self._bg_col
        border = self._border_col
        accent = self._accent
        win.configure(bg=border, padx=1, pady=1)

        tk.Frame(win, bg=accent, width=5).pack(side="left", fill="y")

        inner = tk.Frame(win, bg=bg, padx=22, pady=14)
        inner.pack(side="left", fill="both", expand=True)

        tk.Label(
            inner, text=title, fg=self._text_col, bg=bg, font=("Segoe UI Semibold", 12),
            justify="center", wraplength=380,
        ).pack(fill="x")

        self._sub_lbl = None
        if subtitle:
            self._sub_lbl = tk.Label(
                inner, text=subtitle, fg=self._sub_col, bg=bg, font=("Segoe UI", 10),
                justify="center", wraplength=380,
            )
            self._sub_lbl.pack(fill="x", pady=(3, 0))

        self._prog_bg = None
        self._prog_fill = None
        if progress is not None:
            pg = tk.Canvas(inner, height=4, bg=mix_hex(bg, accent, 0.18), highlightthickness=0, bd=0)
            pg.pack(fill="x", pady=(10, 0))
            self._prog_bg = pg
            self._prog_fill = pg.create_rectangle(
                0, 0, int(280 * max(0.0, min(1.0, progress))), 4, fill=accent, outline=""
            )

        if action_text and on_action:
            def _trigger(_e=None) -> None:
                self._destroy_now()
                try:
                    on_action()
                except Exception:
                    pass

            btn = tk.Label(
                inner, text=action_text, fg=self._btn_text_col, bg=accent,
                font=("Segoe UI", 9, "bold"), padx=16, pady=4, cursor="hand2",
            )
            btn.pack(pady=(10, 0))
            btn.bind("<Button-1>", _trigger)
            inner.bind("<Button-1>", _trigger)

        win.update_idletasks()
        target_w = min(460, max(300, win.winfo_reqwidth()))
        target_h = max(64, win.winfo_reqheight())
        self._target_w, self._target_h = target_w, target_h
        self._win = win
        tx, ty = self._place_xy(target_w, target_h)
        rise = 14
        win.geometry(f"{target_w}x{target_h}+{tx}+{ty + rise}")
        try:
            win.attributes("-alpha", 0.0)
            apply_win11_glass(win.winfo_id(), rounded=True, backdrop="acrylic")
        except Exception:
            pass
        win.deiconify()
        self._pos = (tx, ty)

        def step(p: float) -> None:
            if not win.winfo_exists():
                return
            t = max(0.0, min(1.0, p))
            win.geometry(f"{target_w}x{target_h}+{tx}+{int(round(ty + rise * (1.0 - t)))}")
            try:
                win.attributes("-alpha", t)
            except Exception:
                pass

        animate_value(win, 0.0, 1.0, duration_ms=200, on_step=step, curve="ease_out", state_token=self._morph_token)

        if duration_ms > 0:
            if progress is None:
                self._after_id = self.root.after(duration_ms, self.hide)
            elif progress >= 1.0:
                self._after_id = self.root.after(min(duration_ms, 3000), self.hide)
            else:
                # An operation that never reports back must not leave a toast on screen.
                self._after_id = self.root.after(90_000, self.hide)

    def _destroy_now(self) -> None:
        self._morph_token["cancelled"] = True
        if self._after_id:
            try:
                self.root.after_cancel(self._after_id)
            except Exception:
                pass
            self._after_id = None
        if self._win:
            try:
                self._win.destroy()
            except Exception:
                pass
            self._win = None

    def hide(self) -> None:
        if self._after_id:
            try:
                self.root.after_cancel(self._after_id)
            except Exception:
                pass
            self._after_id = None
        win = self._win
        if not win:
            return
        try:
            if not win.winfo_exists():
                self._win = None
                return
        except Exception:
            self._win = None
            return

        tx, ty = getattr(self, "_pos", (win.winfo_x(), win.winfo_y()))
        tw, th = self._target_w, self._target_h

        def fade_step(p: float) -> None:
            if not win.winfo_exists():
                return
            win.geometry(f"{tw}x{th}+{tx}+{int(round(ty + 8 * p))}")
            try:
                win.attributes("-alpha", max(0.0, 1.0 - p))
            except Exception:
                pass

        animate_value(
            win, 0.0, 1.0, duration_ms=140, on_step=fade_step,
            on_done=self._destroy_now, curve="ease_out", state_token=self._morph_token,
        )
