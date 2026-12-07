"""Custom Canvas timeline with multi-segment cut visualization and zero-overhead playhead updates."""

from __future__ import annotations

import tkinter as tk
from typing import Callable


class TimelineBar(tk.Canvas):
    """Interactive video timeline showing saved cut segments (#1, #2...), active Start/End markers, and playhead."""

    def __init__(
        self,
        master: tk.Misc,
        on_seek: Callable[[float], None] | None = None,
        on_range_change: Callable[[float, float], None] | None = None,
        on_hover_time: Callable[[float, int], None] | None = None,
        on_hover_leave: Callable[[], None] | None = None,
        height: int = 68,
        bg: str = "#1F1F1F",
    ) -> None:
        super().__init__(
            master,
            height=height,
            bg=bg,
            highlightthickness=0,
            bd=0,
            cursor="hand2",
        )
        self.on_seek = on_seek
        self.on_range_change = on_range_change
        self.on_hover_time = on_hover_time
        self.on_hover_leave = on_hover_leave

        self._duration = 10.0
        self._current = 0.0
        self._start = 0.0
        self._end = 10.0
        self._segments: list[tuple[float, float]] = []
        self._markers: list[float] = []
        self._waveform: list[float] = []
        self._drag_mode: str | None = None
        self._snap_active = False
        self._pad_x = 18

        self._playhead_line: int | None = None
        self._playhead_tri: int | None = None
        self._wave_bars: list[tuple[int, float]] = []

        self.bind("<Configure>", lambda _e: self.redraw())
        self.bind("<Button-1>", self._on_press)
        self.bind("<B1-Motion>", self._on_drag)
        self.bind("<ButtonRelease-1>", self._on_release)
        self.bind("<Motion>", self._on_motion)
        self.bind("<Leave>", self._on_leave)

    def set_waveform(self, peaks: list[float]) -> None:
        self._waveform = list(peaks)
        self.redraw()

    def _on_motion(self, event: tk.Event) -> None:
        if self.on_hover_time and self._duration > 0.1:
            sec = self._x_to_sec(event.x)
            self.on_hover_time(sec, int(event.x))

    def _on_leave(self, _event: tk.Event) -> None:
        if self.on_hover_leave:
            self.on_hover_leave()

    def set_duration(self, duration: float, reset_markers: bool = True) -> None:
        self._duration = max(0.1, float(duration))
        if reset_markers:
            self._start = 0.0
            self._end = self._duration
            self._current = 0.0
            self._segments.clear()
        else:
            self._start = min(self._start, self._duration)
            if self._end <= 0.1 or self._end > self._duration:
                self._end = self._duration
        self.redraw()

    def set_segments(self, segments: list[tuple[float, float]]) -> None:
        self._segments = list(segments)
        self.redraw()

    def set_markers(self, markers: list[float]) -> None:
        self._markers = sorted(max(0.0, min(self._duration, float(m))) for m in markers)
        self.redraw()

    def set_current(self, sec: float) -> None:
        self._current = max(0.0, min(self._duration, float(sec)))
        if self._playhead_line and self._playhead_tri:
            px = self._sec_to_x(self._current)
            h = max(48, self.winfo_height())
            self.coords(self._playhead_line, px, 10, px, h - 6)
            self.coords(self._playhead_tri, px - 5, 10, px + 5, 10, px, 17)
            if self._wave_bars:
                sx = self._sec_to_x(self._start)
                ex = self._sec_to_x(self._end)
                for item_id, bx in self._wave_bars:
                    if sx <= bx <= ex:
                        col = "#A3E635" if bx <= px else "#5B8E14"
                    else:
                        col = "#424554"
                    self.itemconfigure(item_id, fill=col)
        else:
            self.redraw()

    def set_start(self, sec: float) -> None:
        self._start = max(0.0, min(float(sec), self._end - 0.25))
        self.redraw()
        if self.on_range_change:
            self.on_range_change(self._start, self._end)

    def set_end(self, sec: float) -> None:
        self._end = min(self._duration, max(float(sec), self._start + 0.25))
        self.redraw()
        if self.on_range_change:
            self.on_range_change(self._start, self._end)

    def get_range(self) -> tuple[float, float]:
        return self._start, self._end

    def _sec_to_x(self, sec: float) -> float:
        w = max(100, self.winfo_width())
        usable = max(1, w - 2 * self._pad_x)
        ratio = max(0.0, min(1.0, sec / self._duration))
        return self._pad_x + ratio * usable

    def _x_to_sec(self, x: float) -> float:
        w = max(100, self.winfo_width())
        usable = max(1, w - 2 * self._pad_x)
        ratio = max(0.0, min(1.0, (x - self._pad_x) / usable))
        return ratio * self._duration

    def _on_press(self, event: tk.Event) -> None:
        # Click on a gold ★ Highlight Marker pin at top to jump right to that moment
        if event.y <= 22 and self._markers:
            for m in self._markers:
                mx = self._sec_to_x(m)
                if abs(event.x - mx) <= 9:
                    jump = max(0.0, m - 1.5)
                    self.set_current(jump)
                    if self.on_seek:
                        self.on_seek(jump)
                    self._drag_mode = None
                    return
        sx = self._sec_to_x(self._start)
        ex = self._sec_to_x(self._end)
        if abs(event.x - sx) <= 12:
            self._drag_mode = "start"
        elif abs(event.x - ex) <= 12:
            self._drag_mode = "end"
        else:
            self._drag_mode = "seek"
        self._apply_drag(event.x)

    def _on_drag(self, event: tk.Event) -> None:
        if self._drag_mode:
            self._apply_drag(event.x)

    def _on_release(self, _event: tk.Event) -> None:
        self._drag_mode = None
        self._snap_active = False
        self.redraw()

    def _apply_drag(self, x: float) -> None:
        sec = self._x_to_sec(x)
        if self._drag_mode in ("start", "end"):
            snap_tol = max(0.25, self._duration * 0.015)
            targets = [self._current]
            for seg_s, seg_e in self._segments:
                targets.extend((seg_s, seg_e))
            closest = min(targets, key=lambda t: abs(t - sec), default=sec)
            if abs(closest - sec) <= snap_tol:
                sec = closest
                self._snap_active = True
            else:
                self._snap_active = False
        if self._drag_mode == "start":
            self.set_start(sec)
        elif self._drag_mode == "end":
            self.set_end(sec)
        elif self._drag_mode == "seek":
            self.set_current(sec)
            if self.on_seek:
                self.on_seek(sec)

    def redraw(self) -> None:
        self.delete("all")
        self._wave_bars.clear()
        w = max(100, self.winfo_width())
        h = max(48, self.winfo_height())

        track_top = 18
        track_bot = h - 15
        x0 = self._pad_x
        x1 = w - self._pad_x

        self.create_rectangle(x0, track_top, x1, track_bot, fill="#2A2A2A", outline="#3A3A3A", width=1)

        # Saved Multi-Cut Segments (#1, #2, ...)
        for idx, (seg_s, seg_e) in enumerate(self._segments, start=1):
            ax = self._sec_to_x(seg_s)
            bx = self._sec_to_x(seg_e)
            self.create_rectangle(ax, track_top, bx, track_bot, fill="#5A4212", outline="#F59E0B", width=2)
            if bx - ax >= 22:
                self.create_text((ax + bx) / 2, (track_top + track_bot) / 2, text=f"#{idx}", fill="#FDE68A", font=("Segoe UI", 9, "bold"))

        # Active [ Start ... End ] selection
        sx = self._sec_to_x(self._start)
        ex = self._sec_to_x(self._end)
        self.create_rectangle(sx, track_top, ex, track_bot, fill="#2C4212", outline="#76B900", width=2)

        # Clean Studio Audio Waveform behind timeline track (resampled crisp capsule bars)
        if self._waveform and x1 > x0 + 24:
            usable_w = x1 - x0
            mid_y = (track_top + track_bot) / 2.0
            half_h = max(3.0, (track_bot - track_top) / 2.0 - 3.0)
            self.create_line(x0 + 2, mid_y, x1 - 2, mid_y, fill="#353844", width=1)

            bar_step = 5.0
            bar_w = 3
            bar_count = max(24, int(usable_w // bar_step))
            src_n = len(self._waveform)
            px_cur = self._sec_to_x(self._current)
            pad_edges = 4.0
            span_w = max(10.0, usable_w - 2 * pad_edges)

            for i in range(bar_count):
                pos = (i + 0.5) / bar_count
                src_f = pos * (src_n - 1)
                lo = int(src_f)
                hi = min(src_n - 1, lo + 1)
                frac = src_f - lo
                amp = self._waveform[lo] * (1.0 - frac) + self._waveform[hi] * frac
                bx = x0 + pad_edges + pos * span_w
                bh = max(2.0, amp * half_h)

                if sx <= bx <= ex:
                    col = "#A3E635" if bx <= px_cur else "#5B8E14"
                else:
                    col = "#424554"

                item_id = self.create_line(
                    bx,
                    mid_y - bh,
                    bx,
                    mid_y + bh,
                    fill=col,
                    width=bar_w,
                    capstyle=tk.ROUND,
                )
                self._wave_bars.append((item_id, bx))

        for i in range(1, 10):
            tx = x0 + (x1 - x0) * (i / 10.0)
            self.create_line(tx, track_top + 2, tx, track_top + 7, fill="#555555", width=1)

        # Epic Moment / Highlight Markers (Gold ★ pins)
        for m in self._markers:
            mx = self._sec_to_x(m)
            self.create_line(mx, 14, mx, track_bot, fill="#FBBF24", width=2, dash=(3, 2))
            self.create_polygon(
                mx, 2, mx + 6, 8, mx, 14, mx - 6, 8,
                fill="#FBBF24", outline="#78350F", width=1,
            )

        # Start Marker [ (magnetic glow when dragged)
        s_glow = self._drag_mode == "start"
        s_col = "#D9F99D" if (s_glow and self._snap_active) else ("#A3E635" if s_glow else "#76B900")
        self.create_line(sx, 5 if s_glow else 6, sx, h - 4, fill=s_col, width=4 if s_glow else 3)
        self.create_rectangle(
            sx - 20, 2, sx + 20, 16, fill=s_col, outline="#FDE68A" if (s_glow and self._snap_active) else "", width=1
        )
        self.create_text(sx, 9, text="[ Start", fill="#0E1703", font=("Segoe UI", 8, "bold"))

        # End Marker ] (magnetic glow when dragged)
        e_glow = self._drag_mode == "end"
        e_col = "#BAE6FD" if (e_glow and self._snap_active) else ("#7DD3FC" if e_glow else "#38BDF8")
        self.create_line(ex, 6, ex, h - (3 if e_glow else 4), fill=e_col, width=4 if e_glow else 3)
        self.create_rectangle(
            ex - 18, h - 16, ex + 18, h - 2, fill=e_col, outline="#FDE68A" if (e_glow and self._snap_active) else "", width=1
        )
        self.create_text(ex, h - 9, text="End ]", fill="#081C26", font=("Segoe UI", 8, "bold"))

        # Playhead
        px = self._sec_to_x(self._current)
        self._playhead_line = self.create_line(px, 10, px, h - 6, fill="#FFFFFF", width=2)
        self._playhead_tri = self.create_polygon(px - 5, 10, px + 5, 10, px, 17, fill="#FFFFFF", outline="")
