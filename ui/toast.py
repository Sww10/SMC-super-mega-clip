"""iPhone Dynamic Island Morphing HUD with spring expansion/contraction, progress bar, and clickable action."""

from __future__ import annotations

import tkinter as tk
from typing import Callable

from ui.apple_theme import ACCENT, BG_SURFACE, TEXT_PRIMARY, TEXT_SECONDARY, animate_value, apply_win11_glass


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
        self._destroy_now()

        win = tk.Toplevel(self.root)
        win.overrideredirect(True)
        win.attributes("-topmost", True)

        is_nvidia = style == "nvidia"
        bg = self._bg_col
        border = self._border_col
        accent = self._accent
        win.configure(bg=border, padx=1, pady=1)

        if is_nvidia:
            tk.Frame(win, bg=accent, width=4).pack(side="left", fill="y")

        inner = tk.Frame(win, bg=bg, padx=16 if is_nvidia else 18, pady=10 if is_nvidia else 11)
        inner.pack(side="left", fill="both", expand=True)

        header = tk.Frame(inner, bg=bg)
        header.pack(fill="x")

        tk.Label(
            header,
            text="◆" if is_nvidia else "●",
            fg=accent,
            bg=bg,
            font=("Segoe UI", 11 if is_nvidia else 10, "bold"),
        ).pack(side="left", padx=(0, 8))

        tk.Label(
            header,
            text=title,
            fg=TEXT_PRIMARY,
            bg=bg,
            font=("Segoe UI", 11, "bold"),
            anchor="w",
            justify="left",
        ).pack(side="left", fill="x", expand=True)

        self._sub_lbl = None
        if subtitle:
            self._sub_lbl = tk.Label(
                inner,
                text=subtitle,
                fg=TEXT_SECONDARY,
                bg=bg,
                font=("Segoe UI", 9),
                anchor="w",
                justify="left",
            )
            self._sub_lbl.pack(fill="x", pady=(3, 0))

        self._prog_bg = None
        self._prog_fill = None
        if progress is not None:
            pg = tk.Canvas(inner, height=4, bg="#2C2C34", highlightthickness=0, bd=0)
            pg.pack(fill="x", pady=(8, 0))
            self._prog_bg = pg
            self._prog_fill = pg.create_rectangle(
                0, 0, int(280 * max(0.0, min(1.0, progress))), 4, fill=ACCENT, outline=""
            )

        if action_text and on_action:
            def _trigger(_e=None) -> None:
                self._destroy_now()
                try:
                    on_action()
                except Exception:
                    pass

            btn = tk.Label(
                inner,
                text=action_text,
                fg="#0E1703",
                bg=ACCENT,
                font=("Segoe UI", 9, "bold"),
                padx=12,
                pady=4,
                cursor="hand2",
            )
            btn.pack(anchor="e", pady=(8, 0))
            btn.bind("<Button-1>", _trigger)
            inner.bind("<Button-1>", _trigger)

        win.update_idletasks()
        target_w = max(290 if is_nvidia else 320, win.winfo_reqwidth())
        target_h = max(44, win.winfo_reqheight())
        sw = win.winfo_screenwidth()
        self._target_w = target_w
        self._target_h = target_h

        if is_nvidia:
            target_x = sw - target_w - 24
            start_x = sw + 12
            win.geometry(f"{target_w}x{target_h}+{start_x}+24")
        else:
            start_w, start_h = 156, 30
            win.geometry(f"{start_w}x{start_h}+{(sw - start_w) // 2}+16")
        try:
            win.attributes("-alpha", 0.0)
            apply_win11_glass(win.winfo_id(), rounded=True, backdrop="acrylic")
        except Exception:
            pass

        self._win = win

        def morph_step(p: float) -> None:
            if not win.winfo_exists():
                return
            if is_nvidia:
                t = max(0.0, min(1.0, p))
                cx = int(round(start_x + (target_x - start_x) * t))
                win.geometry(f"{target_w}x{target_h}+{cx}+24")
            else:
                t = max(0.0, min(1.08, p))
                cw = max(140, int(round(start_w + (target_w - start_w) * t)))
                ch = max(28, int(round(start_h + (target_h - start_h) * min(1.04, t))))
                win.geometry(f"{cw}x{ch}+{(sw - cw) // 2}+16")
            try:
                win.attributes("-alpha", max(0.0, min(1.0, p * 1.35)))
            except Exception:
                pass

        animate_value(win, 0.0, 1.0, duration_ms=175, on_step=morph_step, curve="spring", state_token=self._morph_token)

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

        sw = win.winfo_screenwidth()
        tw, th = max(200, self._target_w), max(36, self._target_h)
        ew, eh = 136, 26

        def contract_step(p: float) -> None:
            if not win.winfo_exists():
                return
            cw = max(120, int(round(tw + (ew - tw) * p)))
            ch = max(24, int(round(th + (eh - th) * p)))
            win.geometry(f"{cw}x{ch}+{(sw - cw) // 2}+16")
            try:
                win.attributes("-alpha", max(0.0, 1.0 - p))
            except Exception:
                pass

        animate_value(
            win,
            0.0,
            1.0,
            duration_ms=125,
            on_step=contract_step,
            on_done=self._destroy_now,
            curve="ease_out",
            state_token=self._morph_token,
        )
