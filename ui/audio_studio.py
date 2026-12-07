"""Simple Pro Multi-Track Audio Timeline Studio (Drag-to-Mute/Duck per Track, Fairlight-lite)."""

from __future__ import annotations

import threading
import tkinter as tk
from pathlib import Path
from typing import Callable

import customtkinter as ctk

from core.media_engine import ClipInfo, extract_audio_waveform, format_duration
from ui.apple_theme import BG_BASE, BG_ELEVATED, BG_SURFACE, BORDER_SUBTLE, SegmentedPillBar

_TRACK_COLORS = ["#76B900", "#818CF8", "#38BDF8", "#F59E0B", "#EC4899", "#A855F7"]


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


class AudioStudioWindow(ctk.CTkToplevel):
    """Intuitive multi-track timeline editor: drag or enter timestamps to mute/lower any track."""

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
    ) -> None:
        super().__init__(master)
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

        self._brush_mult = 0.0  # 0.0 = Mute, 0.2 = Lower/Duck
        self._solo_idx: int | None = None
        self._waveforms: dict[int, list[float]] = {}
        self._lane_canvases: list[dict] = []
        self._ruler_canvas: tk.Canvas | None = None
        self._playhead_job: str | None = None
        self._drag_state: dict = {"idx": None, "t0": 0.0, "t1": 0.0}

        self.title(f"Pro Audio Timeline Studio — {clip.name}")
        self.geometry("1020x580")
        self.minsize(820, 440)
        self.configure(fg_color=BG_BASE)
        self.attributes("-topmost", True)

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
        # Top Header & Primary Actions
        top = ctk.CTkFrame(self, fg_color=BG_SURFACE, height=54, corner_radius=0)
        top.pack(fill="x")
        top.pack_propagate(False)

        ctk.CTkLabel(
            top,
            text="🎛 Pro Audio Timeline Studio",
            font=("Segoe UI", 15, "bold"),
            text_color="#F5F5F7",
        ).pack(side="left", padx=(16, 10))

        ctk.CTkLabel(
            top,
            text="Drag across any audio track to silence/lower that part (e.g. 01:00 → 02:00)",
            font=("Segoe UI", 11),
            text_color="#A1A1AA",
        ).pack(side="left", padx=6)

        ctk.CTkButton(
            top,
            text="💾 Export MP4 Mix",
            width=145,
            height=32,
            fg_color="#76B900",
            hover_color="#5E9400",
            text_color="#0E1703",
            font=("Segoe UI", 12, "bold"),
            command=self._handle_export,
        ).pack(side="right", padx=(6, 14), pady=11)

        self._play_btn = ctk.CTkButton(
            top,
            text="⏸ Pause" if self.is_playing_fn() else "▶ Preview Mix",
            width=118,
            height=32,
            fg_color="#2C4212",
            hover_color="#3D5C1A",
            text_color="#A3E635",
            font=("Segoe UI", 11, "bold"),
            command=self._handle_play,
        )
        self._play_btn.pack(side="right", padx=4, pady=11)

        # Quick Precision Tools Bar
        tools = ctk.CTkFrame(self, fg_color="#1B1B1F", height=48, corner_radius=0)
        tools.pack(fill="x", padx=12, pady=(8, 4))
        tools.pack_propagate(False)

        SegmentedPillBar(
            tools,
            options=["🔇 Mute (0%)", "🔉 Lower (20%)"],
            initial="🔇 Mute (0%)",
            on_change=lambda v: setattr(self, "_brush_mult", 0.0 if "Mute" in v else 0.2),
            height=30,
        ).pack(side="left", padx=(8, 12), pady=9)

        names = [f"T{i + 1}: {self._track_display_name(i, tr)}" for i, tr in enumerate(self.tracks)]
        self._target_track_var = ctk.StringVar(value=names[1] if len(names) > 1 else (names[0] if names else "T1"))
        ctk.CTkOptionMenu(
            tools,
            variable=self._target_track_var,
            values=names or ["T1"],
            width=155,
            height=28,
            fg_color=BG_ELEVATED,
            button_color="#3A3A44",
            font=("Segoe UI", 11, "bold"),
        ).pack(side="left", padx=4)

        ctk.CTkLabel(tools, text="From:", font=("Segoe UI", 11), text_color="#A1A1AA").pack(side="left", padx=(8, 3))
        self._ent_from = ctk.CTkEntry(tools, width=62, height=28, fg_color=BG_BASE, border_color=BORDER_SUBTLE)
        self._ent_from.insert(0, format_duration(self.get_current_sec()))
        self._ent_from.pack(side="left", padx=2)

        ctk.CTkLabel(tools, text="To:", font=("Segoe UI", 11), text_color="#A1A1AA").pack(side="left", padx=(6, 3))
        self._ent_to = ctk.CTkEntry(tools, width=62, height=28, fg_color=BG_BASE, border_color=BORDER_SUBTLE)
        self._ent_to.insert(0, format_duration(min(self.duration_sec, self.get_current_sec() + 10.0)))
        self._ent_to.pack(side="left", padx=2)

        ctk.CTkButton(
            tools,
            text="+ Cut Audio Zone",
            width=124,
            height=28,
            fg_color="#5A4212",
            hover_color="#785818",
            text_color="#FDE68A",
            font=("Segoe UI", 11, "bold"),
            command=self._add_manual_zone,
        ).pack(side="left", padx=(8, 4))

        ctk.CTkButton(
            tools,
            text="✕ Clear Zones",
            width=96,
            height=28,
            fg_color="#2A2A2F",
            hover_color="#7F1D1D",
            text_color="#FCA5A5",
            font=("Segoe UI", 11),
            command=self._clear_all_zones,
        ).pack(side="right", padx=8)

        # Shared Ruler Row aligned right above Lanes
        ruler_row = ctk.CTkFrame(self, fg_color="#18181B", height=26, corner_radius=0)
        ruler_row.pack(fill="x", padx=12, pady=(4, 0))
        ruler_row.pack_propagate(False)
        ctk.CTkLabel(
            ruler_row,
            text="AUDIO TRACKS",
            width=210,
            font=("Segoe UI", 10, "bold"),
            text_color="#7A7A85",
            anchor="w",
        ).pack(side="left", padx=(10, 8))
        self._ruler_canvas = tk.Canvas(ruler_row, height=26, bg="#18181B", highlightthickness=0, bd=0, cursor="hand2")
        self._ruler_canvas.pack(side="left", fill="both", expand=True)
        self._ruler_canvas.bind("<Configure>", lambda _e: self._draw_ruler())
        self._ruler_canvas.bind("<Button-1>", self._on_ruler_click)
        self._ruler_canvas.bind("<B1-Motion>", self._on_ruler_click)

        # Scrollable Track Lanes Container
        self._lanes_scroll = ctk.CTkScrollableFrame(self, fg_color="transparent")
        self._lanes_scroll.pack(fill="both", expand=True, padx=12, pady=(4, 6))
        self._build_track_lanes()

        # Active Mute/Duck Zones Summary Pills at Bottom
        self._zones_bar = ctk.CTkScrollableFrame(
            self, fg_color=BG_SURFACE, height=44, orientation="horizontal", corner_radius=8
        )
        self._zones_bar.pack(fill="x", padx=12, pady=(0, 10))
        self._render_zone_pills()

    def _build_track_lanes(self) -> None:
        self._lane_canvases.clear()
        for idx, tr in enumerate(self.tracks):
            color = _TRACK_COLORS[idx % len(_TRACK_COLORS)]
            row = ctk.CTkFrame(
                self._lanes_scroll, fg_color=BG_SURFACE, border_width=1, border_color=BORDER_SUBTLE, corner_radius=8
            )
            row.pack(fill="x", pady=4)

            # Left Track Header (196px)
            hdr = ctk.CTkFrame(row, fg_color="#1C1C20", width=204, corner_radius=6)
            hdr.pack(side="left", fill="y", padx=4, pady=4)
            hdr.pack_propagate(False)

            top_h = ctk.CTkFrame(hdr, fg_color="transparent")
            top_h.pack(fill="x", padx=6, pady=(6, 2))
            tk.Canvas(top_h, width=8, height=8, bg="#1C1C20", highlightthickness=0).pack(side="left", padx=(0, 4))
            dot_cv = top_h.winfo_children()[-1]
            dot_cv.create_oval(1, 1, 7, 7, fill=color, outline="")

            t_name = self._track_display_name(idx, tr)
            ctk.CTkLabel(
                top_h, text=f"T{idx + 1} • {t_name}"[:20], font=("Segoe UI", 11, "bold"), text_color="#F5F5F7"
            ).pack(side="left")

            st = self.track_controls[idx]["state"] if idx < len(self.track_controls) else {"gain": 1.0, "muted": False}

            solo_btn = ctk.CTkButton(
                top_h,
                text="S",
                width=24,
                height=22,
                fg_color="#2A2A32",
                hover_color="#3B3B48",
                text_color="#FDE68A" if self._solo_idx == idx else "#A1A1AA",
                font=("Segoe UI", 10, "bold"),
            )
            solo_btn.pack(side="right", padx=(2, 0))

            mute_btn = ctk.CTkButton(
                top_h,
                text="🔇" if st["muted"] else "🔊",
                width=26,
                height=22,
                fg_color="#7F1D1D" if st["muted"] else "#2A2A32",
                font=("Segoe UI", 10),
            )
            mute_btn.pack(side="right", padx=2)

            bot_h = ctk.CTkFrame(hdr, fg_color="transparent")
            bot_h.pack(fill="x", padx=6, pady=(2, 6))
            pct_lbl = ctk.CTkLabel(
                bot_h, text="0%" if st["muted"] else f"{int(round(st['gain'] * 100))}%", width=36, font=("Segoe UI", 10), text_color="#A1A1AA"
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
                    fg_color="#7F1D1D" if s_ref["muted"] else "#2A2A32",
                )
                lbl.configure(text="0%" if s_ref["muted"] else f"{int(round(sl_ref.get()))}%")
                self.on_sync_audio()

            def on_solo(i=idx) -> None:
                self._toggle_solo(i)

            sl.configure(command=on_sl)
            mute_btn.configure(command=on_mute)
            solo_btn.configure(command=on_solo)
            sl.pack(side="left", fill="x", expand=True)
            pct_lbl.pack(side="right")

            # Right Interactive Waveform Canvas
            cv = tk.Canvas(row, height=64, bg="#131317", highlightthickness=0, bd=0, cursor="sb_h_double_arrow")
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
                    "pct_lbl": pct_lbl,
                    "slider": sl,
                }
            )

    def _toggle_solo(self, idx: int) -> None:
        if self._solo_idx == idx:
            self._solo_idx = None
            for i, lc in enumerate(self._lane_canvases):
                st = self.track_controls[i]["state"]
                st["muted"] = False
                lc["mute_btn"].configure(text="🔊", fg_color="#2A2A32")
                lc["solo_btn"].configure(fg_color="#2A2A32", text_color="#A1A1AA")
                lc["pct_lbl"].configure(text=f"{int(round(st['gain'] * 100))}%")
        else:
            self._solo_idx = idx
            for i, lc in enumerate(self._lane_canvases):
                st = self.track_controls[i]["state"]
                is_m = i != idx
                st["muted"] = is_m
                lc["mute_btn"].configure(text="🔇" if is_m else "🔊", fg_color="#7F1D1D" if is_m else "#2A2A32")
                lc["solo_btn"].configure(
                    fg_color="#5A4212" if i == idx else "#2A2A32",
                    text_color="#FDE68A" if i == idx else "#A1A1AA",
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
        self._ent_from.delete(0, "end")
        self._ent_from.insert(0, format_duration(t))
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
            self._ent_from.delete(0, "end")
            self._ent_from.insert(0, format_duration(s))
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

    def _add_manual_zone(self) -> None:
        s = _parse_mmss(self._ent_from.get())
        e = _parse_mmss(self._ent_to.get())
        if s is None or e is None or e <= s + 0.1:
            return
        sel = self._target_track_var.get()
        idx = 0
        if sel.startswith("T"):
            try:
                idx = max(0, min(len(self.tracks) - 1, int(sel.split(":")[0][1:]) - 1))
            except ValueError:
                idx = 0
        self._add_region_to_track(idx, s, min(self.duration_sec, e), self._brush_mult)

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
                text_color="#80808D",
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
            cv.create_line(x, 16, x, 26, fill="#4B4B57", width=1)
            cv.create_text(x, 8, text=format_duration(sec), fill="#A1A1AA", font=("Segoe UI", 8))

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
        cv.create_line(0, mid, w, mid, fill="#27272E", width=1)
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
        cv.create_line(px, 0, px, h, fill="#FFFFFF", width=2)

    def _tick_playhead(self) -> None:
        if not self.winfo_exists():
            return
        self._play_btn.configure(text="⏸ Pause" if self.is_playing_fn() else "▶ Preview Mix")
        self._draw_all_lanes()
        self._playhead_job = self.after(120, self._tick_playhead)

    def _handle_play(self) -> None:
        self.on_toggle_play()
        self._play_btn.configure(text="⏸ Pause" if self.is_playing_fn() else "▶ Preview Mix")

    def _handle_export(self) -> None:
        self.destroy()
        self.on_export_mix()
