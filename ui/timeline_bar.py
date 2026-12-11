"""Medal-style Canvas timeline with filmstrip thumbnails, time ruler, multi-track waveform, cuts, and highlight pins."""

from __future__ import annotations

import tkinter as tk
from pathlib import Path
from typing import Callable

from PIL import Image, ImageTk


def _fmt_ruler_sec(sec: float) -> str:
    s = max(0, int(round(sec)))
    m, r = divmod(s, 60)
    h, m = divmod(m, 60)
    if h:
        return f"{h}:{m:02d}:{r:02d}"
    return f"{m}:{r:02d}"


class TimelineBar(tk.Canvas):
    """Interactive video timeline showing time ruler, filmstrip frames, combined audio waveform, and cut handles."""

    def __init__(
        self,
        master: tk.Misc,
        on_seek: Callable[[float], None] | None = None,
        on_range_change: Callable[[float, float], None] | None = None,
        on_hover_time: Callable[[float, int], None] | None = None,
        on_hover_leave: Callable[[], None] | None = None,
        on_segments_change: Callable[[list[tuple[float, float]]], None] | None = None,
        on_segment_select: Callable[[int], None] | None = None,
        on_scrub: Callable[[float], None] | None = None,
        on_scrub_end: Callable[[], None] | None = None,
        height: int = 76,
        bg: str = "#18181C",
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
        self.on_segments_change = on_segments_change
        self.on_segment_select = on_segment_select
        self.on_scrub = on_scrub
        self.on_scrub_end = on_scrub_end
        self._wave_visible = True
        self._sel_seg: int | None = None
        self._open_start: float | None = None
        self._seg_drag: tuple[str, int] | None = None

        self._duration = 10.0
        self._current = 0.0
        self._start = 0.0
        self._end = 10.0
        self._segments: list[tuple[float, float]] = []
        self._markers: list[float] = []
        self._waveform: list[float] = []
        self._filmstrip_paths: list[Path] = []
        self._film_photos: list[ImageTk.PhotoImage] = []
        self._film_cache_key: tuple[int, int, tuple[str, ...]] | None = None
        self._trim_active = False

        self._drag_mode: str | None = None
        self._snap_active = False
        self._pad_x = 18

        self._pal = {
            "timeline_bg": bg,
            "bg_card": "#232329",
            "border": "#363642",
            "accent": "#76B900",
            "accent_soft": "#2C4212",
            "accent_secondary": "#38BDF8",
            "accent_text": "#0E1703",
            "wave_played": "#A3E635",
            "wave_unplayed": "#5B8E14",
            "wave_inactive": "#464957",
            "text_secondary": "#8E92A0",
        }

        self._playhead_line: int | None = None
        self._playhead_tri: int | None = None
        self._wave_bars: list[tuple[int, float]] = []

        self.bind("<Configure>", lambda _e: self.redraw())
        self.bind("<Button-1>", self._on_press)
        self.bind("<B1-Motion>", self._on_drag)
        self.bind("<ButtonRelease-1>", self._on_release)
        self.bind("<Motion>", self._on_motion)
        self.bind("<Leave>", self._on_leave)

    def set_palette(self, pal: dict[str, str]) -> None:
        self._pal.update(
            {
                "timeline_bg": pal.get("timeline_bg", self._pal["timeline_bg"]),
                "bg_card": pal.get("bg_elevated", self._pal["bg_card"]),
                "border": pal.get("border", self._pal["border"]),
                "accent": pal.get("accent", self._pal["accent"]),
                "accent_soft": pal.get("accent_soft", self._pal["accent_soft"]),
                "accent_secondary": pal.get("accent_secondary", self._pal["accent_secondary"]),
                "accent_text": pal.get("accent_text", self._pal["accent_text"]),
                "wave_played": pal.get("wave_played", self._pal["wave_played"]),
                "wave_unplayed": pal.get("wave_unplayed", self._pal["wave_unplayed"]),
                "wave_inactive": pal.get("wave_inactive", self._pal["wave_inactive"]),
                "text_secondary": pal.get("text_secondary", self._pal["text_secondary"]),
            }
        )
        self.configure(bg=self._pal["timeline_bg"])
        self.redraw()

    def set_wave_visible(self, visible: bool) -> None:
        self._wave_visible = bool(visible)
        self.redraw()

    def set_trim_visible(self, visible: bool) -> None:
        self._trim_active = bool(visible)
        self.redraw()

    def set_filmstrip(self, frame_paths: list[Path]) -> None:
        self._filmstrip_paths = list(frame_paths)
        self._film_cache_key = None
        self.redraw()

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

    def set_cut_state(
        self, segments: list[tuple[float, float]], selected: int | None, open_start: float | None
    ) -> None:
        """Update segments, selection and pending Start in a single redraw."""
        self._segments = list(segments)
        self._sel_seg = selected
        self._open_start = None if open_start is None else max(0.0, min(self._duration, float(open_start)))
        self.redraw()

    def set_selected_segment(self, idx: int | None) -> None:
        self._sel_seg = idx
        self.redraw()

    def set_open_start(self, sec: float | None) -> None:
        """In-point that has been set but not closed with End yet."""
        self._open_start = None if sec is None else max(0.0, min(self._duration, float(sec)))
        self.redraw()

    def set_markers(self, markers: list[float]) -> None:
        self._markers = sorted(max(0.0, min(self._duration, float(m))) for m in markers)
        self.redraw()

    def set_current(self, sec: float) -> None:
        self._current = max(0.0, min(self._duration, float(sec)))
        if self._playhead_line and self._playhead_tri:
            px = self._sec_to_x(self._current)
            h = max(56, self.winfo_height())
            self.coords(self._playhead_line, px, 14, px, h - 4)
            self.coords(self._playhead_tri, px - 5, 12, px + 5, 12, px, 19)
            if self._wave_bars:
                sx = self._sec_to_x(self._start)
                ex = self._sec_to_x(self._end)
                wp = self._pal["wave_played"]
                wu = self._pal["wave_unplayed"]
                wi = self._pal["wave_inactive"]
                for item_id, bx in self._wave_bars:
                    if sx <= bx <= ex:
                        col = wp if bx <= px else wu
                    else:
                        col = wi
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
        for i, (seg_s, seg_e) in enumerate(self._segments):
            ax, bx = self._sec_to_x(seg_s), self._sec_to_x(seg_e)
            if abs(event.x - ax) <= 7 and abs(event.x - ax) <= abs(event.x - bx):
                self._seg_drag = ("start", i)
                self._drag_mode = "seg"
                self._sel_seg = i
                if self.on_segment_select:
                    self.on_segment_select(i)
                return
            if abs(event.x - bx) <= 7:
                self._seg_drag = ("end", i)
                self._drag_mode = "seg"
                self._sel_seg = i
                if self.on_segment_select:
                    self.on_segment_select(i)
                return
        sx = self._sec_to_x(self._start)
        ex = self._sec_to_x(self._end)
        if self._trim_active or self._start > 0.15 or self._end < self._duration - 0.15:
            if abs(event.x - sx) <= 12:
                self._drag_mode = "start"
                self._apply_drag(event.x)
                return
            if abs(event.x - ex) <= 12:
                self._drag_mode = "end"
                self._apply_drag(event.x)
                return
        self._drag_mode = "seek"
        self._apply_drag(event.x)

    def _on_drag(self, event: tk.Event) -> None:
        if self._drag_mode:
            self._apply_drag(event.x)

    def _on_release(self, _event: tk.Event) -> None:
        was_seek = self._drag_mode == "seek"
        self._drag_mode = None
        self._seg_drag = None
        self._snap_active = False
        self.redraw()
        if was_seek and self.on_scrub_end:
            self.on_scrub_end()

    def _drag_segment_edge(self, x: float) -> None:
        if not self._seg_drag:
            return
        edge, i = self._seg_drag
        if not (0 <= i < len(self._segments)):
            return
        sec = self._x_to_sec(x)
        snap_tol = max(0.2, self._duration * 0.01)
        if abs(self._current - sec) <= snap_tol:
            sec = self._current
        seg_s, seg_e = self._segments[i]
        lo_bound = self._segments[i - 1][1] if i > 0 else 0.0
        hi_bound = self._segments[i + 1][0] if i + 1 < len(self._segments) else self._duration
        if edge == "start":
            seg_s = max(lo_bound, min(sec, seg_e - 0.25))
        else:
            seg_e = min(hi_bound, max(sec, seg_s + 0.25))
        self._segments[i] = (seg_s, seg_e)
        self.redraw()
        if self.on_segments_change:
            self.on_segments_change(list(self._segments))

    def _apply_drag(self, x: float) -> None:
        if self._drag_mode == "seg":
            self._drag_segment_edge(x)
            return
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
            if self.on_scrub:
                self.on_scrub(sec)
            elif self.on_seek:
                self.on_seek(sec)

    def _ensure_film_photos(self, track_w: int, track_h: int) -> None:
        key = (track_w, track_h, tuple(str(p) for p in self._filmstrip_paths))
        if self._film_cache_key == key:
            return
        self._film_cache_key = key
        self._film_photos.clear()
        if not self._filmstrip_paths or track_w < 60 or track_h < 18:
            return
        n = len(self._filmstrip_paths)
        tile_w = max(24, int(track_w / n) + 1)
        for p in self._filmstrip_paths:
            try:
                if not p.is_file():
                    continue
                with Image.open(p) as im:
                    im_resized = im.convert("RGB").resize((tile_w, track_h), Image.Resampling.BILINEAR)
                    # Subtle dark tint so waveform & playhead stay crisp over thumbnails
                    dark = Image.new("RGB", (tile_w, track_h), (12, 14, 18))
                    blended = Image.blend(im_resized, dark, 0.12)
                    self._film_photos.append(ImageTk.PhotoImage(blended))
            except Exception:
                continue

    def redraw(self) -> None:
        self.delete("all")
        self._wave_bars.clear()
        w = max(120, self.winfo_width())
        h = max(56, self.winfo_height())

        track_top = 18
        track_bot = h - 8
        track_h = max(20, track_bot - track_top)
        x0 = self._pad_x
        x1 = w - self._pad_x
        usable_w = max(20, x1 - x0)

        # 1) Medal-style Time Ruler along top edge (0:00 ... duration)
        tick_count = max(4, min(10, int(usable_w // 95)))
        txt_col = self._pal["text_secondary"]
        for i in range(tick_count + 1):
            frac = i / tick_count
            tx = x0 + usable_w * frac
            tsec = self._duration * frac
            self.create_line(tx, 12, tx, 17, fill=self._pal["border"], width=1)
            anc = "w" if i == 0 else ("e" if i == tick_count else "center")
            self.create_text(tx, 7, text=_fmt_ruler_sec(tsec), fill=txt_col, font=("Segoe UI", 8), anchor=anc)

        # 2) Base Track & Filmstrip Thumbnails
        self.create_rectangle(
            x0, track_top, x1, track_bot, fill=self._pal["bg_card"], outline=self._pal["border"], width=1
        )
        if self._filmstrip_paths:
            self._ensure_film_photos(int(usable_w), int(track_h))
            if self._film_photos:
                n_ph = len(self._film_photos)
                step_w = usable_w / n_ph
                for idx, ph in enumerate(self._film_photos):
                    tx = int(round(x0 + idx * step_w))
                    self.create_image(tx, track_top, image=ph, anchor="nw")

        # 3) Cut segments (selected one is brighter, edges can be dragged)
        for idx, (seg_s, seg_e) in enumerate(self._segments):
            ax = self._sec_to_x(seg_s)
            bx = self._sec_to_x(seg_e)
            selected = idx == self._sel_seg
            col = "#FBBF24" if selected else "#F59E0B"
            self.create_rectangle(
                ax, track_top, bx, track_bot, fill=col, outline="", stipple="gray25" if selected else "gray12"
            )
            self.create_rectangle(ax, track_top, bx, track_bot, fill="", outline=col, width=3 if selected else 2)
            for ex_ in (ax, bx):
                self.create_rectangle(ex_ - 2, track_top - 2, ex_ + 2, track_bot + 2, fill=col, outline="")
            if bx - ax >= 40:
                self.create_text(
                    (ax + bx) / 2,
                    track_top + 10,
                    text=f"#{idx + 1}  {_fmt_ruler_sec(seg_e - seg_s)}",
                    fill="#FFF3C4" if selected else "#FDE68A",
                    font=("Segoe UI", 8, "bold"),
                )

        # 3b) Start pressed but End not yet: show the pending in-point
        if self._open_start is not None:
            ox = self._sec_to_x(self._open_start)
            self.create_line(ox, track_top - 2, ox, track_bot + 2, fill="#2DD4BF", width=3)
            self.create_text(ox + 4, track_top + 9, text="Start", fill="#99F6E4", anchor="w", font=("Segoe UI", 8, "bold"))

        # 4) Active Trim Selection Border
        sx = self._sec_to_x(self._start)
        ex = self._sec_to_x(self._end)
        accent = self._pal["accent"]
        sec_col = self._pal["accent_secondary"]
        has_custom_trim = self._trim_active or self._start > 0.15 or self._end < self._duration - 0.15
        if has_custom_trim:
            self.create_rectangle(sx, track_top, ex, track_bot, fill="", outline=accent, width=2)

        # 5) Waveform: a slim strip along the bottom edge so the filmstrip frames stay clearly visible
        if self._wave_visible and self._waveform and usable_w > 24:
            strip_h = max(14.0, track_h * 0.30)
            base_y = track_bot - 2
            self.create_rectangle(x0 + 1, base_y - strip_h, x1 - 1, track_bot - 1,
                                  fill="#0B0C10", outline="", stipple="gray50")
            half_h = strip_h - 2.0
            bar_step = 4.0
            bar_w = 2.0
            bar_count = max(28, int(usable_w // bar_step))
            src_n = len(self._waveform)
            px_cur = self._sec_to_x(self._current)
            pad_edges = 4.0
            span_w = max(10.0, usable_w - 2 * pad_edges)
            wp = self._pal["wave_played"]
            wu = self._pal["wave_unplayed"]
            wi = self._pal["wave_inactive"]

            for i in range(bar_count):
                pos = (i + 0.5) / bar_count
                src_f = pos * (src_n - 1)
                lo = int(src_f)
                hi = min(src_n - 1, lo + 1)
                frac = src_f - lo
                amp = self._waveform[lo] * (1.0 - frac) + self._waveform[hi] * frac
                bx = x0 + pad_edges + pos * span_w
                bh = max(1.0, amp * half_h)

                if sx <= bx <= ex:
                    col = wp if bx <= px_cur else wu
                else:
                    col = wi

                item_id = self.create_line(bx, base_y, bx, base_y - bh, fill=col, width=bar_w)
                self._wave_bars.append((item_id, bx))

        # 6) Highlight Markers (Gold pins)
        for m in self._markers:
            mx = self._sec_to_x(m)
            self.create_line(mx, 14, mx, track_bot, fill="#FBBF24", width=2, dash=(3, 2))
            self.create_polygon(
                mx, 2, mx + 6, 8, mx, 14, mx - 6, 8,
                fill="#FBBF24", outline="#78350F", width=1,
            )

        # 7) Trim Handles (shown crisp when Trim editor is open or active)
        if has_custom_trim:
            s_glow = self._drag_mode == "start"
            s_col = "#D9F99D" if (s_glow and self._snap_active) else accent
            self.create_line(sx, track_top - 2, sx, track_bot + 2, fill=s_col, width=4 if s_glow else 3)
            self.create_rectangle(sx - 18, track_top - 1, sx + 18, track_top + 12, fill=s_col, outline="", width=0)
            self.create_text(sx, track_top + 5, text="[ In", fill=self._pal["accent_text"], font=("Segoe UI", 8, "bold"))

            e_glow = self._drag_mode == "end"
            e_col = sec_col
            self.create_line(ex, track_top - 2, ex, track_bot + 2, fill=e_col, width=4 if e_glow else 3)
            self.create_rectangle(ex - 20, track_bot - 12, ex + 20, track_bot + 1, fill=e_col, outline="", width=0)
            self.create_text(ex, track_bot - 6, text="Out ]", fill="#081C26", font=("Segoe UI", 8, "bold"))

        # 8) Playhead
        px = self._sec_to_x(self._current)
        self._playhead_line = self.create_line(px, 14, px, h - 4, fill="#FFFFFF", width=2)
        self._playhead_tri = self.create_polygon(px - 5, 12, px + 5, 12, px, 19, fill="#FFFFFF", outline="")
