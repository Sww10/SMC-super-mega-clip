"""Simple Pro Multi-Track Audio Timeline Studio (Drag-to-Mute/Duck per Track, Fairlight-lite)."""

from __future__ import annotations

import threading
import tkinter as tk
from pathlib import Path
from typing import Callable

import customtkinter as ctk

from ui.themes import get_theme as _P, mix as _mix

from core.media_engine import ClipInfo, extract_audio_waveform, format_duration
from ui.apple_theme import BG_BASE, BG_ELEVATED, BG_SURFACE, BORDER_SUBTLE, SegmentedPillBar

_TRACK_COLORS = [_P()["accent"], "#818CF8", "#38BDF8", "#F59E0B", "#EC4899", "#A855F7"]


def _parse_mmss(text: str) -> float | None:
    t = text.strip()
    if not t:
        return None
    try:
        if ":" in t:
            parts = [float(x) for x in t.split(":")]
            if len(parts) == 2:
                return max(0.0, parts[0] * 60.0 + parts[1])
            if len(parts) == 3:
                return max(0.0, parts[0] * 3600.0 + parts[1] * 60.0 + parts[2])
        return max(0.0, float(t))
    except ValueError:
        return None


class AudioStudioPanel(ctk.CTkFrame):
    """Docked multi-track audio studio: per-track volume/mute/solo, play-one-track, drag to mute/lower zones."""

    def __init__(
        self,
        master: ctk.CTkBaseClass,
        clip: ClipInfo,
        duration_sec: float,
        tracks: list[dict],
        track_labels: dict[str, str],
        track_controls: list[dict],
        track_regions: dict[int, list[tuple[float, float, float]]],
        get_current_sec: Callable[[], float],
        on_seek: Callable[[float], None],
        on_toggle_play: Callable[[], None],
        on_sync_audio: Callable[[], None],
        on_export_mix: Callable[[], None],
        is_playing_fn: Callable[[], bool],
        on_close: Callable[[], None] | None = None,
    ) -> None:
        super().__init__(master, fg_color=BG_SURFACE, corner_radius=8)
        self.clip = clip
        self.duration_sec = max(1.0, float(duration_sec))
        self.tracks = tracks
        self.track_labels = track_labels
        self.track_controls = track_controls
        self.track_regions = track_regions
        self.get_current_sec = get_current_sec
        self.on_seek = on_seek
        self.on_toggle_play = on_toggle_play
        self.on_sync_audio = on_sync_audio
        self.on_export_mix = on_export_mix
        self.is_playing_fn = is_playing_fn
        self.on_close = on_close

        self._brush_mult = 0.0  # 0.0 = Mute, 0.2 = Lower/Duck
        self._solo_idx: int | None = None
        self._waveforms: dict[int, list[float]] = {}
        self._lane_canvases: list[dict] = []
        self._ruler_canvas: tk.Canvas | None = None
        self._playhead_job: str | None = None
        self._drag_state: dict = {"idx": None, "t0": 0.0, "t1": 0.0}

        self._build_ui()
        self._load_waveforms_async()
        self._tick_playhead()
        self.bind("<Destroy>", self._on_destroy)

    def _on_destroy(self, _e=None) -> None:
        if self._playhead_job is not None:
            try:
                self.after_cancel(self._playhead_job)
            except Exception:
                pass
            self._playhead_job = None

    def _track_display_name(self, idx: int, tr: dict) -> str:
        return self.track_labels.get(str(idx), tr.get("title", f"Track {idx + 1}"))

    def _build_ui(self) -> None:
        # One compact toolbar: title | zone tools | export
        tools = ctk.CTkFrame(self, fg_color="transparent", height=40)
        tools.pack(fill="x", padx=10, pady=(8, 2))

        ctk.CTkLabel(
            tools, text="🎛 Audio Studio", font=("Segoe UI", 13, "bold"), text_color=_P()["text_primary"]
        ).pack(side="left", padx=(2, 12))

        ctk.CTkButton(
            tools, text="✕", width=28, height=28, fg_color="transparent", hover_color=_P()["bg_hover"],
            text_color=_P()["text_secondary"], font=("Segoe UI", 12, "bold"), command=self._handle_close,
        ).pack(side="right", padx=(2, 0))

        ctk.CTkButton(
            tools, text="💾 Save mix as MP4", width=130, height=28, fg_color=_P()["accent"],
            hover_color=_P()["accent_hover"], text_color=_P()["accent_text"], font=("Segoe UI", 11, "bold"),
            command=self._handle_export,
        ).pack(side="right", padx=(6, 4))

        ctk.CTkButton(
            tools, text="✕ Clear zones", width=96, height=28, fg_color=_P()["bg_elevated"],
            hover_color="#7F1D1D", text_color="#FCA5A5", font=("Segoe UI", 11),
            command=self._clear_all_zones,
        ).pack(side="right", padx=4)

        ctk.CTkLabel(
            tools, text="Drag across a track to silence that part  ·  right-click a silenced part to bring it back",
            font=("Segoe UI", 11), text_color=_P()["text_secondary"],
        ).pack(side="left", padx=4)

        # Shared Ruler Row aligned right above Lanes
        ruler_row = ctk.CTkFrame(self, fg_color=_P()["bg_sidebar"], height=26, corner_radius=0)
        ruler_row.pack(fill="x", padx=10, pady=(4, 0))
        ruler_row.pack_propagate(False)
        ctk.CTkLabel(
            ruler_row,
            text="AUDIO TRACKS",
            width=232,
            font=("Segoe UI", 10, "bold"),
            text_color=_P()["text_secondary"],
            anchor="w",
        ).pack(side="left", padx=(10, 8))
        self._ruler_canvas = tk.Canvas(ruler_row, height=26, bg=_P()["bg_sidebar"], highlightthickness=0, bd=0, cursor="hand2")
        self._ruler_canvas.pack(side="left", fill="both", expand=True)
        self._ruler_canvas.bind("<Configure>", lambda _e: self._draw_ruler())
        self._ruler_canvas.bind("<Button-1>", self._on_ruler_click)
        self._ruler_canvas.bind("<B1-Motion>", self._on_ruler_click)

        # Scrollable Track Lanes Container
        self._lanes_scroll = ctk.CTkFrame(self, fg_color="transparent")
        self._lanes_scroll.pack(fill="x", padx=10, pady=(2, 4))
        self._build_track_lanes()

        # Active Mute/Duck Zones Summary Pills at Bottom
        self._zones_bar = ctk.CTkScrollableFrame(
            self, fg_color=_P()["bg_sidebar"], height=40, orientation="horizontal", corner_radius=8
        )
        self._zones_bar.pack(fill="x", padx=10, pady=(0, 10))
        self._render_zone_pills()

    def _build_track_lanes(self) -> None:
        self._lane_canvases.clear()
        for idx, tr in enumerate(self.tracks):
            color = _TRACK_COLORS[idx % len(_TRACK_COLORS)]
            row = ctk.CTkFrame(
                self._lanes_scroll, fg_color=BG_SURFACE, border_width=1, border_color=BORDER_SUBTLE, corner_radius=8
            )
            row.pack(fill="x", pady=2)

            # Left Track Header (196px)
            hdr = ctk.CTkFrame(row, fg_color=_P()["bg_surface"], width=226, height=54, corner_radius=6)
            hdr.pack(side="left", fill="y", padx=4, pady=4)
            hdr.pack_propagate(False)

            top_h = ctk.CTkFrame(hdr, fg_color="transparent")
            top_h.pack(fill="x", padx=6, pady=(6, 2))
            tk.Canvas(top_h, width=8, height=8, bg=_P()["bg_surface"], highlightthickness=0).pack(side="left", padx=(0, 4))
            dot_cv = top_h.winfo_children()[-1]
            dot_cv.create_oval(1, 1, 7, 7, fill=color, outline="")

            t_name = self._track_display_name(idx, tr)
            ctk.CTkLabel(
                top_h, text=f"{t_name}"[:14], font=("Segoe UI", 11, "bold"), text_color=_P()["text_primary"]
            ).pack(side="left")

            st = self.track_controls[idx]["state"] if idx < len(self.track_controls) else {"gain": 1.0, "muted": False}

            solo_btn = None
            only_btn = ctk.CTkButton(
                top_h, text="▶", width=24, height=22, fg_color=_P()["accent_soft"], hover_color=_P()["accent_hover"],
                text_color=_P()["accent"], font=("Segoe UI", 10, "bold"),
                command=lambda i=idx: self._play_only(i),
            )
            only_btn.pack(side="right", padx=(2, 0))

            mute_btn = ctk.CTkButton(
                top_h,
                text="🔇" if st["muted"] else "🔊",
                width=26,
                height=22,
                fg_color="#7F1D1D" if st["muted"] else _P()["bg_elevated"],
                font=("Segoe UI", 10),
            )
            mute_btn.pack(side="right", padx=2)

            bot_h = ctk.CTkFrame(hdr, fg_color="transparent")
            bot_h.pack(fill="x", padx=6, pady=(2, 6))
            pct_lbl = ctk.CTkLabel(
                bot_h, text="0%" if st["muted"] else f"{int(round(st['gain'] * 100))}%", width=36, font=("Segoe UI", 10), text_color=_P()["text_secondary"]
            )
            sl = ctk.CTkSlider(
                bot_h, from_=0, to=200, width=140, progress_color=color, button_color=color
            )
            sl.set(min(200, max(0, st["gain"] * 100.0)))

            def on_sl(val: float, s_ref=st, lbl=pct_lbl) -> None:
                s_ref["gain"] = float(val) / 100.0
                lbl.configure(text="0%" if s_ref["muted"] else f"{int(round(val))}%")
                self.on_sync_audio()

            def on_mute(s_ref=st, mb=mute_btn, lbl=pct_lbl, sl_ref=sl) -> None:
                s_ref["muted"] = not s_ref["muted"]
                mb.configure(
                    text="🔇" if s_ref["muted"] else "🔊",
                    fg_color="#7F1D1D" if s_ref["muted"] else _P()["bg_elevated"],
                )
                lbl.configure(text="0%" if s_ref["muted"] else f"{int(round(sl_ref.get()))}%")
                self.on_sync_audio()

            def on_solo(i=idx) -> None:
                self._toggle_solo(i)

            sl.configure(command=on_sl)
            mute_btn.configure(command=on_mute)
            sl.pack(side="left", fill="x", expand=True)
            pct_lbl.pack(side="right")

            # Right Interactive Waveform Canvas
            cv = tk.Canvas(row, height=54, bg=_P()["timeline_bg"], highlightthickness=0, bd=0, cursor="sb_h_double_arrow")
            cv.pack(side="left", fill="both", expand=True, padx=(4, 6), pady=4)
            cv.bind("<Configure>", lambda _e, i=idx: self._draw_lane(i))
            cv.bind("<ButtonPress-1>", lambda ev, i=idx: self._on_lane_press(ev, i))
            cv.bind("<B1-Motion>", lambda ev, i=idx: self._on_lane_drag(ev, i))
            cv.bind("<ButtonRelease-1>", lambda ev, i=idx: self._on_lane_release(ev, i))
            cv.bind("<Button-3>", lambda ev, i=idx: self._on_lane_right_click(ev, i))

            self._lane_canvases.append(
                {
                    "idx": idx,
                    "canvas": cv,
                    "color": color,
                    "mute_btn": mute_btn,
                    "solo_btn": solo_btn,
                    "only_btn": only_btn,
                    "pct_lbl": pct_lbl,
                    "slider": sl,
                }
            )

    def _play_only(self, idx: int) -> None:
        """Hear just this track (starts playback). Press the same button again: every track comes back."""
        if self._solo_idx == idx:
            self._toggle_solo(idx)  # un-solo: all tracks audible again
            return
        self._toggle_solo(idx)
        if not self.is_playing_fn():
            self.on_toggle_play()

    def _toggle_solo(self, idx: int) -> None:
        if self._solo_idx == idx:
            self._solo_idx = None
            for i, lc in enumerate(self._lane_canvases):
                st = self.track_controls[i]["state"]
                st["muted"] = False
                lc["mute_btn"].configure(text="🔊", fg_color=_P()["bg_elevated"])
                lc["only_btn"].configure(fg_color=_P()["accent_soft"], text_color=_P()["accent"])
                lc["pct_lbl"].configure(text=f"{int(round(st['gain'] * 100))}%")
        else:
            self._solo_idx = idx
            for i, lc in enumerate(self._lane_canvases):
                st = self.track_controls[i]["state"]
                is_m = i != idx
                st["muted"] = is_m
                lc["mute_btn"].configure(text="🔇" if is_m else "🔊", fg_color="#7F1D1D" if is_m else _P()["bg_elevated"])
                ob = lc.get("only_btn")
                if ob is not None:
                    ob.configure(
                        fg_color=_P()["accent"] if i == idx else _P()["accent_soft"],
                        text_color=_P()["accent_text"] if i == idx else _P()["accent"],
                    )
                lc["pct_lbl"].configure(text="0%" if is_m else f"{int(round(st['gain'] * 100))}%")
        self.on_sync_audio()

    def _load_waveforms_async(self) -> None:
        def worker() -> None:
            for idx in range(len(self.tracks)):
                peaks = extract_audio_waveform(self.clip.path, bins=260, audio_index=idx)
                if peaks:
                    self._waveforms[idx] = peaks
                    try:
                        self.after(0, lambda i=idx: self._draw_lane(i))
                    except Exception:
                        break

        threading.Thread(target=worker, daemon=True).start()

    def _x_to_sec(self, cv: tk.Canvas, x: float) -> float:
        w = max(1, cv.winfo_width())
        frac = max(0.0, min(1.0, x / w))
        return frac * self.duration_sec

    def _sec_to_x(self, cv: tk.Canvas, sec: float) -> float:
        w = max(1, cv.winfo_width())
        return max(0.0, min(float(w), (sec / self.duration_sec) * w))

    def _on_ruler_click(self, ev) -> None:
        if not self._ruler_canvas:
            return
        t = self._x_to_sec(self._ruler_canvas, ev.x)
        self.on_seek(t)
        self._draw_all_lanes()

    def _on_lane_press(self, ev, idx: int) -> None:
        cv = self._lane_canvases[idx]["canvas"]
        t = self._x_to_sec(cv, ev.x)
        self._drag_state = {"idx": idx, "t0": t, "t1": t}
        self._draw_lane(idx)

    def _on_lane_drag(self, ev, idx: int) -> None:
        if self._drag_state.get("idx") != idx:
            return
        cv = self._lane_canvases[idx]["canvas"]
        self._drag_state["t1"] = self._x_to_sec(cv, ev.x)
        self._draw_lane(idx)

    def _on_lane_release(self, ev, idx: int) -> None:
        if self._drag_state.get("idx") != idx:
            return
        cv = self._lane_canvases[idx]["canvas"]
        t0 = float(self._drag_state["t0"])
        t1 = self._x_to_sec(cv, ev.x)
        self._drag_state["idx"] = None
        s, e = min(t0, t1), max(t0, t1)
        if e - s < 0.35:
            # Single click seeks playhead cleanly
            self.on_seek(s)
            self._draw_all_lanes()
            return
        self._add_region_to_track(idx, s, e, self._brush_mult)

    def _on_lane_right_click(self, ev, idx: int) -> None:
        cv = self._lane_canvases[idx]["canvas"]
        t = self._x_to_sec(cv, ev.x)
        regs = self.track_regions.get(idx, [])
        kept = [r for r in regs if not (r[0] <= t <= r[1])]
        if len(kept) != len(regs):
            self.track_regions[idx] = kept
            self.on_sync_audio()
            self._draw_lane(idx)
            self._render_zone_pills()

    def _add_region_to_track(self, idx: int, s: float, e: float, mult: float) -> None:
        regs = self.track_regions.setdefault(idx, [])
        regs.append((round(s, 2), round(e, 2), round(mult, 2)))
        regs.sort(key=lambda r: r[0])
        self.on_sync_audio()
        self._draw_lane(idx)
        self._render_zone_pills()

    def _remove_zone(self, idx: int, pos: int) -> None:
        regs = self.track_regions.get(idx, [])
        if 0 <= pos < len(regs):
            regs.pop(pos)
            self.on_sync_audio()
            self._draw_lane(idx)
            self._render_zone_pills()

    def _clear_all_zones(self) -> None:
        self.track_regions.clear()
        self.on_sync_audio()
        self._draw_all_lanes()
        self._render_zone_pills()

    def _render_zone_pills(self) -> None:
        for ch in self._zones_bar.winfo_children():
            ch.destroy()
        any_zone = False
        for idx, regs in sorted(self.track_regions.items()):
            tr_name = self._track_display_name(idx, self.tracks[idx]) if idx < len(self.tracks) else f"Track {idx + 1}"
            for pos, (s, e, mult) in enumerate(regs):
                any_zone = True
                is_mute = mult <= 0.02
                pill = ctk.CTkFrame(
                    self._zones_bar,
                    fg_color="#3B181C" if is_mute else "#382A0E",
                    border_width=1,
                    border_color="#EF4444" if is_mute else "#F59E0B",
                    corner_radius=6,
                )
                pill.pack(side="left", padx=(0, 6), pady=4)
                txt = f"T{idx + 1} ({tr_name}) {'🔇 Mute' if is_mute else f'🔉 {int(mult*100)}%'} {format_duration(s)}→{format_duration(e)}"
                ctk.CTkButton(
                    pill,
                    text=txt,
                    height=24,
                    fg_color="transparent",
                    hover_color="#4F2227" if is_mute else "#4F3B13",
                    text_color="#FECACA" if is_mute else "#FDE68A",
                    font=("Segoe UI", 10, "bold"),
                    command=lambda sec=s: self.on_seek(sec),
                ).pack(side="left", padx=(6, 2))
                ctk.CTkButton(
                    pill,
                    text="✕",
                    width=22,
                    height=22,
                    fg_color="transparent",
                    hover_color="#7F1D1D",
                    text_color="#FCA5A5",
                    font=("Segoe UI", 10, "bold"),
                    command=lambda i=idx, p=pos: self._remove_zone(i, p),
                ).pack(side="left", padx=(0, 3))

        if not any_zone:
            ctk.CTkLabel(
                self._zones_bar,
                text="No audio mute zones yet — drag on any track above (or set From/To timestamps) to silence specific moments.",
                font=("Segoe UI", 11),
                text_color=_P()["text_secondary"],
            ).pack(side="left", padx=10, pady=6)

    def _draw_ruler(self) -> None:
        cv = self._ruler_canvas
        if not cv:
            return
        cv.delete("all")
        w = max(100, cv.winfo_width())
        steps = 8
        for i in range(steps + 1):
            frac = i / steps
            x = max(16, min(w - 18, int(frac * w)))
            sec = frac * self.duration_sec
            cv.create_line(x, 16, x, 26, fill=_P()["border"], width=1)
            cv.create_text(x, 8, text=format_duration(sec), fill=_P()["text_secondary"], font=("Segoe UI", 8))

    def _draw_all_lanes(self) -> None:
        for i in range(len(self._lane_canvases)):
            self._draw_lane(i)

    def _draw_lane(self, idx: int) -> None:
        if idx >= len(self._lane_canvases):
            return
        info = self._lane_canvases[idx]
        cv: tk.Canvas = info["canvas"]
        col: str = info["color"]
        cv.delete("all")

        w = max(120, cv.winfo_width())
        h = max(48, cv.winfo_height())
        mid = h / 2.0

        # Waveform
        peaks = self._waveforms.get(idx) or []
        cv.create_line(0, mid, w, mid, fill=_P()["border"], width=1)
        if peaks:
            n = len(peaks)
            bar_count = max(40, min(n, w // 4))
            step_x = w / bar_count
            for b in range(bar_count):
                p_idx = min(n - 1, int((b / bar_count) * n))
                amp = peaks[p_idx]
                bh = max(2.0, amp * (h * 0.42))
                x = b * step_x + step_x * 0.5
                cv.create_line(x, mid - bh, x, mid + bh, fill=col, width=2, capstyle=tk.ROUND)

        # Saved Mute / Lower Regions
        for s, e, mult in self.track_regions.get(idx, []):
            x0 = self._sec_to_x(cv, s)
            x1 = self._sec_to_x(cv, e)
            is_mute = mult <= 0.02
            fill_c = "#6B191E" if is_mute else "#614412"
            bord_c = "#EF4444" if is_mute else "#F59E0B"
            cv.create_rectangle(x0, 2, x1, h - 2, fill=fill_c, outline=bord_c, width=2, stipple="gray50")
            if x1 - x0 >= 44:
                lbl = "🔇 MUTE" if is_mute else f"🔉 {int(mult*100)}%"
                cv.create_text((x0 + x1) / 2, mid, text=lbl, fill="#FFFFFF", font=("Segoe UI", 9, "bold"))

        # Active Drag Selection
        if self._drag_state.get("idx") == idx:
            t0, t1 = self._drag_state["t0"], self._drag_state["t1"]
            x0 = self._sec_to_x(cv, min(t0, t1))
            x1 = self._sec_to_x(cv, max(t0, t1))
            cv.create_rectangle(x0, 2, x1, h - 2, fill="#1E3A5F", outline="#38BDF8", width=2, stipple="gray25")

        # Live Playhead
        px = self._sec_to_x(cv, self.get_current_sec())
        cv.create_line(px, 0, px, h, fill="#FFFFFF", width=2, tags="ph")

    def _tick_playhead(self) -> None:
        if not self.winfo_exists():
            return
        try:
            for info in self._lane_canvases:
                cv = info["canvas"]
                px = self._sec_to_x(cv, self.get_current_sec())
                h = max(48, cv.winfo_height())
                if cv.find_withtag("ph"):
                    cv.coords("ph", px, 0, px, h)
                else:
                    self._draw_lane(info["idx"])
        except Exception:
            pass
        self._playhead_job = self.after(80, self._tick_playhead)

    def _handle_play(self) -> None:
        self.on_toggle_play()

    def _handle_export(self) -> None:
        self.on_export_mix()

    def _handle_close(self) -> None:
        if self.on_close:
            self.on_close()


AudioStudioWindow = AudioStudioPanel  # old name kept for imports
