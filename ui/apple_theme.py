"""Apple-inspired surface hierarchy, iOS spring physics animations, Sliding Pill Bar, iOS Toggle Switches, and Spotlight."""

from __future__ import annotations

import ctypes
import math
import time
import tkinter as tk
from typing import Callable

import customtkinter as ctk

# Cohesive macOS / iOS Pro dark palette tokens
BG_BASE = "#141416"
BG_SIDEBAR = "#1B1B1E"
BG_SURFACE = "#202024"
BG_ELEVATED = "#2A2A2F"
BG_HOVER = "#34343A"
BORDER_SUBTLE = "#323238"
ACCENT = "#76B900"
ACCENT_IOS = "#34C759"
ACCENT_HOVER = "#5E9400"
ACCENT_DARK_TEXT = "#0E1703"
TEXT_PRIMARY = "#F5F5F7"
TEXT_SECONDARY = "#A1A1AA"

_DWMWA_USE_IMMERSIVE_DARK_MODE = 20
_DWMWA_WINDOW_CORNER_PREFERENCE = 33
_DWMWA_SYSTEMBACKDROP_TYPE = 38
_DWMWCP_ROUND = 2
_DWMSBT_MAINWINDOW = 2
_DWMSBT_TRANSIENTWINDOW = 3


def lerp_color(hex1: str, hex2: str, t: float) -> str:
    """Linearly interpolate between two #RRGGBB hex colors."""
    t = max(0.0, min(1.0, t))
    h1 = hex1.lstrip("#")
    h2 = hex2.lstrip("#")
    if len(h1) != 6 or len(h2) != 6:
        return hex2
    r1, g1, b1 = int(h1[0:2], 16), int(h1[2:4], 16), int(h1[4:6], 16)
    r2, g2, b2 = int(h2[0:2], 16), int(h2[2:4], 16), int(h2[4:6], 16)
    r = int(round(r1 + (r2 - r1) * t))
    g = int(round(g1 + (g2 - g1) * t))
    b = int(round(b1 + (b2 - b1) * t))
    return f"#{r:02x}{g:02x}{b:02x}"


def apply_win11_glass(hwnd: int, rounded: bool = True, backdrop: str = "none") -> None:
    """Apply safe Windows 11 DWM rounded corners, dark mode, and optional Acrylic/Mica backdrop."""
    if not hwnd:
        return
    try:
        dwmapi = ctypes.windll.dwmapi
        val_dark = ctypes.c_int(1)
        dwmapi.DwmSetWindowAttribute(
            hwnd, _DWMWA_USE_IMMERSIVE_DARK_MODE, ctypes.byref(val_dark), ctypes.sizeof(val_dark)
        )
        if rounded:
            val_round = ctypes.c_int(_DWMWCP_ROUND)
            dwmapi.DwmSetWindowAttribute(
                hwnd, _DWMWA_WINDOW_CORNER_PREFERENCE, ctypes.byref(val_round), ctypes.sizeof(val_round)
            )
        if backdrop in ("mica", "acrylic"):
            btype = _DWMSBT_TRANSIENTWINDOW if backdrop == "acrylic" else _DWMSBT_MAINWINDOW
            val_bg = ctypes.c_int(btype)
            dwmapi.DwmSetWindowAttribute(
                hwnd, _DWMWA_SYSTEMBACKDROP_TYPE, ctypes.byref(val_bg), ctypes.sizeof(val_bg)
            )
    except Exception:
        pass


def animate_value(
    widget: tk.Misc,
    start: float,
    end: float,
    duration_ms: int,
    on_step: Callable[[float], None],
    on_done: Callable[[], None] | None = None,
    curve: str = "ease_out",
    state_token: dict | None = None,
) -> dict:
    """Cancelable 60fps iOS animation driver ('ease_out', 'spring', or 'quart')."""
    token = state_token if state_token is not None else {}
    old_job = token.get("job")
    if old_job is not None:
        try:
            widget.after_cancel(old_job)
        except Exception:
            pass
    token["cancelled"] = False
    token["val"] = start

    dur_s = max(0.05, duration_ms / 1000.0)
    t0 = time.perf_counter()

    def ease(t: float) -> float:
        if curve == "spring":
            # Subtle damped iOS spring overshoot (~3.5% bounce cleanly damped to 1.0)
            return 1.0 - math.exp(-6.2 * t) * math.cos(t * math.pi * 1.45)
        if curve == "quart":
            return 1.0 - (1.0 - t) ** 4
        return 1.0 - (1.0 - t) ** 3

    def tick() -> None:
        if token.get("cancelled"):
            return
        try:
            if not widget.winfo_exists():
                return
        except Exception:
            return
        t = min(1.0, (time.perf_counter() - t0) / dur_s)
        eased = 1.0 if t >= 1.0 else ease(t)
        val = start + (end - start) * eased
        token["val"] = val
        try:
            on_step(val)
        except Exception:
            token["job"] = None
            return
        if t < 1.0:
            token["job"] = widget.after(10, tick)
        else:
            token["job"] = None
            if on_done:
                try:
                    on_done()
                except Exception:
                    pass

    token["job"] = widget.after(10, tick)
    return token


def animate_alpha(
    widget: tk.Misc,
    start: float = 0.0,
    end: float = 1.0,
    duration_ms: int = 120,
    on_done: Callable[[], None] | None = None,
) -> None:
    """Smooth 60fps ease-out opacity transition without blocking Tk's event loop."""
    try:
        widget.attributes("-alpha", max(0.0, min(1.0, start)))
    except Exception:
        pass
    animate_value(
        widget,
        start,
        end,
        duration_ms,
        on_step=lambda v: widget.attributes("-alpha", max(0.0, min(1.0, v))),
        on_done=on_done,
        curve="ease_out",
    )


class iOSSwitch(ctk.CTkFrame):
    """iPhone-style animated capsule Toggle Switch compatible with tk.BooleanVar."""

    def __init__(
        self,
        master: ctk.CTkBaseClass,
        text: str = "",
        variable: tk.BooleanVar | None = None,
        command: Callable[[], None] | None = None,
        width: int = 42,
        height: int = 22,
        active_color: str = ACCENT_IOS,
    ) -> None:
        super().__init__(master, fg_color="transparent")
        self._var = variable if variable is not None else tk.BooleanVar(value=False)
        self._cmd = command
        self._sw_w = width
        self._sw_h = height
        self._active_col = active_color
        self._prog = 1.0 if self._var.get() else 0.0
        self._anim_token: dict = {}

        # Pick nearest opaque dark canvas backdrop to avoid harsh box edges
        parent_bg = BG_SURFACE
        try:
            fg = master.cget("fg_color")
            if isinstance(fg, str) and fg.startswith("#"):
                parent_bg = fg
        except Exception:
            pass

        self._canvas = tk.Canvas(
            self,
            width=self._sw_w,
            height=self._sw_h,
            bg=parent_bg,
            highlightthickness=0,
            bd=0,
            cursor="hand2",
        )
        self._canvas.pack(side="left", padx=(0, 8 if text else 0))
        self._canvas.bind("<Button-1>", self._on_toggle)

        if text:
            lbl = ctk.CTkLabel(
                self,
                text=text,
                font=("Segoe UI", 12),
                text_color=TEXT_PRIMARY,
                cursor="hand2",
            )
            lbl.pack(side="left")
            lbl.bind("<Button-1>", self._on_toggle)

        self._var.trace_add("write", lambda *_: self._sync_from_var())
        self._draw_switch(self._prog)

    def get(self) -> bool:
        return bool(self._var.get())

    def set(self, value: bool) -> None:
        self._var.set(bool(value))

    def _on_toggle(self, _e=None) -> None:
        self._var.set(not bool(self._var.get()))
        if self._cmd:
            try:
                self._cmd()
            except Exception:
                pass

    def _sync_from_var(self) -> None:
        target = 1.0 if self._var.get() else 0.0
        animate_value(
            self._canvas,
            self._prog,
            target,
            duration_ms=135,
            on_step=self._draw_switch,
            curve="spring",
            state_token=self._anim_token,
        )

    def _draw_switch(self, p: float) -> None:
        self._prog = p
        self._canvas.delete("all")
        w, h = self._sw_w, self._sw_h
        pad = 2
        track_col = lerp_color("#3A3A44", self._active_col, max(0.0, min(1.0, p)))
        # Draw smooth capsule track
        self._canvas.create_line(
            h / 2, h / 2, w - h / 2, h / 2, fill=track_col, width=h - 2, capstyle=tk.ROUND
        )
        d = h - pad * 2 - 2
        x_travel = w - pad * 2 - d - 2
        kx = pad + 1 + max(0.0, min(1.0, p)) * x_travel
        ky = (h - d) / 2
        self._canvas.create_oval(kx, ky, kx + d, ky + d, fill="#FFFFFF", outline="")


class SegmentedPillBar(ctk.CTkFrame):
    """iOS Segmented Control with smoothly gliding pill highlight."""

    def __init__(
        self,
        master: ctk.CTkBaseClass,
        options: list[str],
        initial: str | None = None,
        on_change: Callable[[str], None] | None = None,
        height: int = 30,
    ) -> None:
        super().__init__(master, fg_color=BG_SURFACE, corner_radius=9, border_width=1, border_color=BORDER_SUBTLE)
        self._values = list(options)
        self._on_change = on_change
        self._value = initial if initial in self._values else (self._values[0] if self._values else "")
        self._height = height
        self._btn_h = max(22, height - 4)
        self._anim_token: dict = {}

        # Compute clean tab widths
        self._widths = [max(54, len(opt) * 8 + 18) for opt in self._values]
        self._spans: list[tuple[float, float]] = []
        cur_x = 3.0
        for w in self._widths:
            self._spans.append((cur_x, cur_x + w))
            cur_x += w + 2.0
        total_w = max(80, int(cur_x + 1))

        self._canvas = tk.Canvas(
            self,
            width=total_w,
            height=height,
            bg=BG_SURFACE,
            highlightthickness=0,
            bd=0,
            cursor="hand2",
        )
        self._canvas.pack(padx=1, pady=1)

        idx = self._values.index(self._value) if self._value in self._values else 0
        s0, s1 = self._spans[idx] if self._spans else (3.0, 57.0)
        self._pill_x0 = s0
        self._pill_x1 = s1
        self._hover_idx: int | None = None

        self._canvas.bind("<Button-1>", self._on_click)
        self._canvas.bind("<Motion>", self._on_motion)
        self._canvas.bind("<Leave>", self._on_leave)
        self._redraw()

    def _hit_idx(self, x: float) -> int | None:
        for i, (x0, x1) in enumerate(self._spans):
            if x0 <= x <= x1:
                return i
        return None

    def _on_click(self, ev: tk.Event) -> None:
        idx = self._hit_idx(ev.x)
        if idx is not None:
            self.select(self._values[idx], notify=True)

    def _on_motion(self, ev: tk.Event) -> None:
        idx = self._hit_idx(ev.x)
        if idx != self._hover_idx:
            self._hover_idx = idx
            self._redraw()

    def _on_leave(self, _ev=None) -> None:
        if self._hover_idx is not None:
            self._hover_idx = None
            self._redraw()

    def get(self) -> str:
        return self._value

    def select(self, value: str, notify: bool = False) -> None:
        if value not in self._values:
            return
        changed = value != self._value
        self._value = value
        idx = self._values.index(value)
        start_x0, start_x1 = self._pill_x0, self._pill_x1
        end_x0, end_x1 = self._spans[idx]

        def step(t: float) -> None:
            self._pill_x0 = start_x0 + (end_x0 - start_x0) * t
            self._pill_x1 = start_x1 + (end_x1 - start_x1) * t
            self._redraw()

        animate_value(self._canvas, 0.0, 1.0, duration_ms=145, on_step=step, curve="spring", state_token=self._anim_token)
        if notify and changed and self._on_change:
            self._on_change(value)

    def _redraw(self) -> None:
        c = self._canvas
        c.delete("all")
        h = self._height
        pad_y = 3
        # Faint hover ghost
        if self._hover_idx is not None and self._values[self._hover_idx] != self._value:
            hx0, hx1 = self._spans[self._hover_idx]
            cy = h / 2.0
            c.create_line(hx0 + 9, cy, hx1 - 9, cy, fill=BG_ELEVATED, width=h - pad_y * 2, capstyle=tk.ROUND)

        # Sliding elevated active pill
        cy = h / 2.0
        px0, px1 = self._pill_x0, self._pill_x1
        c.create_line(px0 + 9, cy, px1 - 9, cy, fill="#383842", width=h - pad_y * 2, capstyle=tk.ROUND)

        for i, (opt, (x0, x1)) in enumerate(zip(self._values, self._spans)):
            is_sel = opt == self._value
            col = TEXT_PRIMARY if is_sel else TEXT_SECONDARY
            c.create_text(
                (x0 + x1) / 2.0,
                cy,
                text=opt,
                fill=col,
                font=("Segoe UI", 10, "bold" if is_sel else "normal"),
            )


class SpotlightDialog(ctk.CTkToplevel):
    """Floating Apple Spotlight quick-finder (Ctrl+K / Ctrl+F) for clips, games & actions."""

    def __init__(
        self,
        master: tk.Misc,
        entries_fn: Callable[[str], list[dict]],
        on_close: Callable[[], None] | None = None,
    ) -> None:
        super().__init__(master)
        self._entries_fn = entries_fn
        self._on_close = on_close
        self._results: list[dict] = []
        self._row_btns: list[ctk.CTkButton] = []
        self._sel_idx = 0

        self.overrideredirect(True)
        self.attributes("-topmost", True)
        self.configure(fg_color=BG_BASE)

        sw = self.winfo_screenwidth()
        sh = self.winfo_screenheight()
        w, h = 580, 390
        self.geometry(f"{w}x{h}+{(sw - w) // 2}+{max(60, int(sh * 0.22))}")

        shell = ctk.CTkFrame(
            self,
            fg_color=BG_SURFACE,
            corner_radius=14,
            border_width=1,
            border_color="#45454F",
        )
        shell.pack(fill="both", expand=True)

        search_row = ctk.CTkFrame(shell, fg_color="transparent")
        search_row.pack(fill="x", padx=16, pady=(14, 10))
        ctk.CTkLabel(search_row, text="⌘", font=("Segoe UI", 18, "bold"), text_color=ACCENT).pack(
            side="left", padx=(0, 10)
        )
        self._query_var = ctk.StringVar()
        self._query_var.trace_add("write", lambda *_: self._refresh_results())
        self._entry = ctk.CTkEntry(
            search_row,
            textvariable=self._query_var,
            placeholder_text="Spotlight Search — Clips, Games, or Commands (Esc to close)...",
            height=38,
            fg_color=BG_ELEVATED,
            border_color=BORDER_SUBTLE,
            font=("Segoe UI", 14),
            text_color=TEXT_PRIMARY,
        )
        self._entry.pack(side="left", fill="x", expand=True)

        ctk.CTkFrame(shell, height=1, fg_color=BORDER_SUBTLE).pack(fill="x", padx=12)

        self._list_frame = ctk.CTkScrollableFrame(shell, fg_color="transparent")
        self._list_frame.pack(fill="both", expand=True, padx=10, pady=(6, 10))

        self.update_idletasks()
        try:
            apply_win11_glass(self.winfo_id(), rounded=True, backdrop="acrylic")
        except Exception:
            pass

        self.bind("<Escape>", lambda _e: self.close())
        self.bind("<Down>", lambda _e: self._move_sel(1))
        self.bind("<Up>", lambda _e: self._move_sel(-1))
        self.bind("<Return>", lambda _e: self._activate_selected())
        self.bind("<FocusOut>", self._on_focus_out)

        self._refresh_results()
        animate_alpha(self, 0.0, 1.0, 110)
        self._entry.focus_set()

    def _on_focus_out(self, _event=None) -> None:
        self.after(90, self._check_focus)

    def _check_focus(self) -> None:
        try:
            if not self.winfo_exists():
                return
            focused = self.focus_get()
            if focused is None or str(focused).split(".")[1] != self.winfo_name():
                self.close()
        except Exception:
            pass

    def _refresh_results(self) -> None:
        for child in self._list_frame.winfo_children():
            child.destroy()
        self._row_btns.clear()

        self._results = self._entries_fn(self._query_var.get().strip())[:14]
        self._sel_idx = 0
        if not self._results:
            ctk.CTkLabel(
                self._list_frame,
                text="No matching clips or actions found",
                font=("Segoe UI", 12),
                text_color=TEXT_SECONDARY,
            ).pack(pady=40)
            return

        for idx, item in enumerate(self._results):
            btn = ctk.CTkButton(
                self._list_frame,
                text=f"  {item.get('icon', '🎬')}   {item['title']}    •    {item.get('subtitle', '')}",
                height=36,
                anchor="w",
                corner_radius=8,
                font=("Segoe UI", 12, "bold" if idx == 0 else "normal"),
                fg_color=BG_HOVER if idx == 0 else "transparent",
                hover_color=BG_HOVER,
                text_color=TEXT_PRIMARY,
                command=lambda it=item: self._run_item(it),
            )
            btn.pack(fill="x", pady=2)
            self._row_btns.append(btn)

    def _move_sel(self, delta: int) -> None:
        if not self._row_btns:
            return
        self._sel_idx = (self._sel_idx + delta) % len(self._row_btns)
        for idx, btn in enumerate(self._row_btns):
            btn.configure(fg_color=BG_HOVER if idx == self._sel_idx else "transparent")

    def _activate_selected(self) -> None:
        if self._results and 0 <= self._sel_idx < len(self._results):
            self._run_item(self._results[self._sel_idx])

    def _run_item(self, item: dict) -> None:
        cb = item.get("action")
        self.close()
        if cb:
            cb()

    def close(self) -> None:
        try:
            self.destroy()
        except Exception:
            pass
        if self._on_close:
            self._on_close()
