"""Capture page: video quality, live audio levels and what gets recorded.

Shortcuts, replay buttons and the microphone mode live in Settings, so nothing is duplicated.
"""

from __future__ import annotations

import threading
import tkinter as tk
from typing import Callable

import customtkinter as ctk

from config import AppConfig, save_config
from core.obs_client import OBSWebSocketClient
from core.obs_config import (
    QUALITY_PRESETS,
    PCProfile,
    active_preset_key,
    apply_obs_quality_settings,
    detect_pc_profile,
    estimate_mb_per_minute,
    read_obs_settings_summary,
)
from ui import theme_engine
from ui.apple_theme import iOSSwitch

_AUDIO_NAMES = {
    "mic/aux": "Microphone",
    "discord audio": "Discord",
    "other apps audio": "Other apps",
    "game audio": "Game",
    "game": "Game",
    "desktop audio": "Everything else",
}
_SOURCE_NAMES = {
    "monitor_capture": "Screen",
    "game_capture": "Game window",
    "window_capture": "Window",
    "display_capture": "Screen",
}
_CODECS = {
    "NVIDIA H.264 (recommended)": "obs_nvenc_h264_tex",
    "NVIDIA HEVC (smaller files)": "obs_nvenc_hevc_tex",
    "NVIDIA AV1": "obs_nvenc_av1_tex",
    "CPU x264 (no NVIDIA card)": "obs_x264",
}
_CONTAINERS = {"MP4 (safe, recommended)": "hybrid_mp4", "MKV (survives crashes)": "mkv"}


class OBSStudioControlPanel(ctk.CTkFrame):
    def __init__(
        self,
        master: ctk.CTkBaseClass,
        obs_client: OBSWebSocketClient,
        cfg: AppConfig,
        on_close: Callable[[], None],
        on_notify: Callable[[str, str], None],
        on_hotkeys_updated: Callable[[], None] | None = None,
        on_pause_hotkeys: Callable[[], None] | None = None,
        on_resume_hotkeys: Callable[[], None] | None = None,
        on_open_settings: Callable[[], None] | None = None,
    ) -> None:
        super().__init__(master, fg_color="#181818", corner_radius=0)
        self.obs = obs_client
        self.cfg = cfg
        self.on_close = on_close
        self.on_notify = on_notify
        self.on_open_settings = on_open_settings

        self._pc = PCProfile("Detecting GPU...", 0.0, 0.0, 4, "balanced", "")
        self._scene_name = ""
        self._scene_items: list[dict] = []
        self._summary: dict = {}
        self._preset_btns: dict[str, ctk.CTkFrame] = {}
        self._build_ui()
        threading.Thread(target=self._detect_pc_async, daemon=True).start()

    # ------------------------------------------------------------------ layout
    def _card(self, title: str, hint: str = "") -> ctk.CTkFrame:
        box = ctk.CTkFrame(self._scroll, fg_color="#212121", corner_radius=10)
        box.pack(fill="x", pady=(0, 12))
        ctk.CTkLabel(box, text=title, font=("Segoe UI", 13, "bold"), text_color="#F5F5F7", anchor="w").pack(
            fill="x", padx=16, pady=(12, 0 if hint else 8)
        )
        if hint:
            ctk.CTkLabel(
                box, text=hint, font=("Segoe UI", 11), text_color="#9A9AA5", anchor="w", justify="left",
                wraplength=780,
            ).pack(fill="x", padx=16, pady=(2, 8))
        return box

    def _build_ui(self) -> None:
        top = ctk.CTkFrame(self, fg_color="#242424", height=54, corner_radius=0)
        top.pack(fill="x")
        top.pack_propagate(False)
        ctk.CTkLabel(top, text="Capture & Quality", font=("Segoe UI", 15, "bold"), text_color="#FFFFFF").pack(
            side="left", padx=16
        )
        ctk.CTkButton(
            top, text="‹", width=30, height=30, fg_color="transparent", hover_color="#3A3A3A",
            font=("Segoe UI", 16), command=self.on_close,
        ).pack(side="right", padx=(2, 10))
        more = ctk.CTkButton(
            top, text="⋯", width=34, height=30, fg_color="transparent", hover_color="#3A3A3A",
            font=("Segoe UI", 16, "bold"),
        )
        more.pack(side="right", padx=2)

        def show_menu() -> None:
            m = tk.Menu(self, tearoff=0, bg=theme_engine.tc("#26262B"), fg=theme_engine.tc("#F5F5F7"), activebackground=theme_engine.tc("#76B900"),
                        activeforeground=theme_engine.tc("#0E1703"), bd=0, relief="flat")
            m.add_command(label="Refresh this page", command=self.refresh_state)
            m.add_command(label="Restart the capture engine", command=self.obs.restart_obs)
            try:
                m.tk_popup(more.winfo_rootx(), more.winfo_rooty() + more.winfo_height())
            finally:
                m.grab_release()

        more.configure(command=show_menu)

        self._scroll = ctk.CTkScrollableFrame(self, fg_color="transparent")
        self._scroll.pack(fill="both", expand=True, padx=14, pady=10)

        # ---- 1. quality
        q = self._card(
            "Video quality",
            "Pick one. Bigger numbers look sharper but make bigger files. Sizes are a real limit, "
            "so a 3 minute clip will not surprise you.",
        )
        self._hw_lbl = ctk.CTkLabel(q, text="", font=("Segoe UI", 11), text_color="#76B900", anchor="w", justify="left", wraplength=780)
        self._hw_lbl.pack(fill="x", padx=16, pady=(0, 6))
        self._preset_row = ctk.CTkFrame(q, fg_color="transparent")
        self._preset_row.pack(fill="x", padx=12, pady=(0, 4))
        for c in range(4):
            self._preset_row.grid_columnconfigure(c, weight=1, uniform="p")
        self._size_lbl = ctk.CTkLabel(q, text="", font=("Segoe UI", 12), text_color="#D4D4D8", anchor="w")
        self._size_lbl.pack(fill="x", padx=16, pady=(4, 6))
        self._render_preset_cards()

        self._adv_open = False
        self._adv_btn = ctk.CTkButton(
            q, text="More options ▾", width=130, height=28, fg_color="#2A2A31", hover_color="#3A3A44",
            font=("Segoe UI", 10, "bold"), command=self._toggle_advanced,
        )
        self._adv_btn.pack(anchor="w", padx=16, pady=(0, 12))
        self._adv = ctk.CTkFrame(q, fg_color="#1A1A1D", corner_radius=8)
        self._build_advanced(self._adv)

        # ---- 2. instant replay summary (edited in Settings)
        r = self._card("Instant Replay")
        row = ctk.CTkFrame(r, fg_color="transparent")
        row.pack(fill="x", padx=16, pady=(0, 14))
        self._replay_lbl = ctk.CTkLabel(row, text="", font=("Segoe UI", 12), text_color="#D4D4D8", anchor="w", justify="left")
        self._replay_lbl.pack(side="left")
        ctk.CTkButton(
            row, text="Edit buttons…", width=120, height=30, fg_color="#2A2A31", hover_color="#3A3A44",
            font=("Segoe UI", 11, "bold"), command=lambda: self.on_open_settings() if self.on_open_settings else None,
        ).pack(side="right")

        # ---- 3. audio levels
        a = self._card("Audio levels", "These change how loud each track is in new recordings.")
        self._audio_list_frame = ctk.CTkFrame(a, fg_color="transparent")
        self._audio_list_frame.pack(fill="x", padx=16, pady=(0, 12))

        # ---- 4. sources
        s = self._card("What is recorded")
        mouse_row = ctk.CTkFrame(s, fg_color="transparent")
        mouse_row.pack(fill="x", padx=16, pady=(0, 6))
        self._follow_mouse_var = ctk.BooleanVar(value=bool(getattr(self.cfg, "follow_mouse_monitor", False)))
        iOSSwitch(
            mouse_row, text="Follow my mouse between monitors", variable=self._follow_mouse_var,
            command=self._on_toggle_follow_mouse,
        ).pack(anchor="w")
        ctk.CTkLabel(
            mouse_row, text="Only useful with two or more screens: records the screen your mouse is on.",
            font=("Segoe UI", 10), text_color="#8E92A0", anchor="w",
        ).pack(fill="x", padx=(52, 0))
        self._sources_list_frame = ctk.CTkFrame(s, fg_color="transparent")
        self._sources_list_frame.pack(fill="x", padx=16, pady=(4, 12))

    # ------------------------------------------------------------------ quality
    def _render_preset_cards(self) -> None:
        for c in self._preset_row.winfo_children():
            c.destroy()
        self._preset_btns.clear()
        active = active_preset_key(self._summary) if self._summary else ""
        for col, (key, p) in enumerate(QUALITY_PRESETS.items()):
            is_active = key == active
            is_rec = key == self._pc.recommended_preset
            box = ctk.CTkFrame(
                self._preset_row, corner_radius=10, fg_color="#24360E" if is_active else "#1A1A1D",
                border_width=2 if is_active else 1, border_color="#76B900" if is_active else "#343438",
            )
            box.grid(row=0, column=col, padx=4, pady=4, sticky="nsew")
            tag = "ACTIVE" if is_active else ("RECOMMENDED" if is_rec else "")
            ctk.CTkLabel(
                box, text=tag or " ", font=("Segoe UI", 9, "bold"),
                text_color="#A3E635" if is_active else "#FBBF24", anchor="w",
            ).pack(fill="x", padx=12, pady=(8, 0))
            ctk.CTkLabel(box, text=p.label, font=("Segoe UI", 15, "bold"), text_color="#F5F5F7", anchor="w").pack(
                fill="x", padx=12
            )
            ctk.CTkLabel(
                box, text=f"{p.height}p · {p.fps} fps", font=("Segoe UI", 11), text_color="#D4D4D8", anchor="w"
            ).pack(fill="x", padx=12)
            ctk.CTkLabel(
                box, text=f"≈ {p.mb_per_minute:.0f} MB per minute", font=("Segoe UI", 11, "bold"),
                text_color="#A3E635" if is_active else "#9A9AA5", anchor="w",
            ).pack(fill="x", padx=12, pady=(2, 4))
            ctk.CTkLabel(
                box, text=p.description, font=("Segoe UI", 10), text_color="#8E92A0", anchor="w", justify="left",
                wraplength=170,
            ).pack(fill="x", padx=12, pady=(0, 8))
            ctk.CTkButton(
                box, text="In use" if is_active else "Use this", height=30, corner_radius=8,
                fg_color="#2E2E34" if is_active else "#76B900", hover_color="#3A3A44" if is_active else "#5E9400",
                text_color="#8E92A0" if is_active else "#0E1703", font=("Segoe UI", 11, "bold"),
                state="disabled" if is_active else "normal", command=lambda pp=p: self._select_preset(pp),
            ).pack(fill="x", padx=12, pady=(0, 12))
            self._preset_btns[key] = box
        if self._summary:
            mb = estimate_mb_per_minute(self._summary)
            rc = str(self._summary.get("rate_control", "")).upper()
            note = "" if rc not in ("CQP", "CRF") else "  (this profile has no size limit, pick a preset above)"
            self._size_lbl.configure(
                text=f"Now: {self._summary.get('width')}x{self._summary.get('height')} at {self._summary.get('fps')} fps"
                f"  ·  a 3 minute clip is about {mb * 3:.0f} MB{note}"
            )

    def _toggle_advanced(self) -> None:
        self._adv_open = not self._adv_open
        if self._adv_open:
            self._adv.pack(fill="x", padx=16, pady=(0, 14))
            self._adv_btn.configure(text="Fewer options ▴")
        else:
            self._adv.pack_forget()
            self._adv_btn.configure(text="More options ▾")

    def _build_advanced(self, box: ctk.CTkFrame) -> None:
        def row(label: str) -> ctk.CTkFrame:
            r = ctk.CTkFrame(box, fg_color="transparent")
            r.pack(fill="x", padx=12, pady=5)
            ctk.CTkLabel(r, text=label, width=150, anchor="w", font=("Segoe UI", 11)).pack(side="left")
            return r

        self._res_var = ctk.StringVar(value="1920x1080")
        ctk.CTkOptionMenu(
            row("Resolution"), variable=self._res_var, width=140, height=28, fg_color="#2E2E34",
            values=["1280x720", "1920x1080", "2560x1440", "3840x2160"],
        ).pack(side="left")
        self._fps_var = ctk.StringVar(value="60")
        ctk.CTkOptionMenu(
            row("Frames per second"), variable=self._fps_var, width=140, height=28, fg_color="#2E2E34",
            values=["30", "60", "120"],
        ).pack(side="left")
        self._enc_var = ctk.StringVar(value="NVIDIA H.264 (recommended)")
        ctk.CTkOptionMenu(
            row("Video encoder"), variable=self._enc_var, width=250, height=28, fg_color="#2E2E34",
            values=list(_CODECS.keys()),
        ).pack(side="left")
        kb = row("Bitrate (kbps)")
        self._kbps_ent = ctk.CTkEntry(kb, width=100, height=28, fg_color="#171717", border_color="#353535")
        self._kbps_ent.pack(side="left")
        ctk.CTkLabel(
            kb, text="  10000 = about 80 MB per minute", font=("Segoe UI", 10), text_color="#8E92A0"
        ).pack(side="left")
        self._fmt_var = ctk.StringVar(value="MP4 (safe, recommended)")
        ctk.CTkOptionMenu(
            row("File type"), variable=self._fmt_var, width=250, height=28, fg_color="#2E2E34",
            values=list(_CONTAINERS.keys()),
        ).pack(side="left")
        self._ab_var = ctk.StringVar(value="192")
        ctk.CTkOptionMenu(
            row("Audio quality (kbps)"), variable=self._ab_var, width=140, height=28, fg_color="#2E2E34",
            values=["128", "160", "192", "256", "320"],
        ).pack(side="left")
        ctk.CTkButton(
            box, text="Save these options", width=170, height=32, fg_color="#76B900", hover_color="#5E9400",
            text_color="#0E1703", font=("Segoe UI", 11, "bold"), command=self._apply_custom_quality,
        ).pack(anchor="w", padx=12, pady=(6, 12))

    def _detect_pc_async(self) -> None:
        pc = detect_pc_profile()
        self._pc = pc
        txt = (
            f"Your PC: {pc.gpu_name}"
            + (f" ({pc.vram_gb} GB video memory)" if pc.vram_gb > 0 else "")
            + f", {pc.ram_gb} GB RAM.  {pc.advice_text}"
        )
        try:
            self.after(0, lambda: (self._hw_lbl.configure(text=txt), self._render_preset_cards()))
        except Exception:
            pass

    # ------------------------------------------------------------------ state
    def refresh_state(self) -> None:
        self._summary = read_obs_settings_summary(mode=getattr(self.obs, "mode", None))
        sm = self._summary
        self._res_var.set(f"{sm['width']}x{sm['height']}")
        self._fps_var.set(str(sm["fps"]))
        enc_low = str(sm.get("encoder", "")).lower()
        for label, ident in _CODECS.items():
            if ident == sm.get("encoder"):
                self._enc_var.set(label)
                break
        else:
            self._enc_var.set(
                "NVIDIA HEVC (smaller files)" if "hevc" in enc_low
                else "NVIDIA AV1" if "av1" in enc_low
                else "NVIDIA H.264 (recommended)" if "nvenc" in enc_low
                else "CPU x264 (no NVIDIA card)"
            )
        self._kbps_ent.delete(0, "end")
        self._kbps_ent.insert(0, str(sm.get("bitrate", 10000)))
        self._fmt_var.set("MKV (survives crashes)" if str(sm.get("rec_format")) == "mkv" else "MP4 (safe, recommended)")
        ab = str(sm.get("audio_bitrate", 192))
        self._ab_var.set(ab if ab in ("128", "160", "192", "256", "320") else "192")
        self._render_preset_cards()

        slots = [s for s in (getattr(self.cfg, "replay_slots", None) or []) if s.get("enabled", True)]
        if slots:
            parts = []
            for s in slots:
                m, sec = divmod(int(s["seconds"]), 60)
                hk = (s.get("hotkey") or "").upper().replace("+", " + ")
                parts.append(f"{m}:{sec:02d}" + (f" ({hk})" if hk else ""))
            self._replay_lbl.configure(text="Buttons: " + "   ·   ".join(parts))

        if not self.obs.status.connected:
            self._render_audio_list([])
            self._render_sources_list("", [])
            return
        self.obs.fetch_audio_inputs(lambda items: self.after(0, lambda: self._render_audio_list(items)))
        self.obs.fetch_scene_sources(lambda sc, items: self.after(0, lambda: self._render_sources_list(sc, items)))

    # ------------------------------------------------------------------ audio / sources
    def _render_audio_list(self, items: list[dict]) -> None:
        for c in self._audio_list_frame.winfo_children():
            c.destroy()
        if not items:
            msg = "The capture engine is starting. Levels will show here in a moment." if not self.obs.status.connected else "No audio sources yet."
            ctk.CTkLabel(self._audio_list_frame, text=msg, font=("Segoe UI", 11), text_color="#909090").pack(anchor="w", pady=4)
            return
        for item in items:
            row = ctk.CTkFrame(self._audio_list_frame, fg_color="#1A1A1D", corner_radius=8)
            row.pack(fill="x", pady=3)
            name = item["name"]
            nice = _AUDIO_NAMES.get(name.lower(), name)
            pct = int(round(item["volume_mul"] * 100))
            ctk.CTkLabel(row, text=nice, width=130, anchor="w", font=("Segoe UI", 12, "bold")).pack(
                side="left", padx=(14, 8), pady=8
            )
            pct_lbl = ctk.CTkLabel(row, text=f"{pct}%", width=42, font=("Segoe UI", 11), text_color="#A0A0A0")

            def on_slide(val: float, n: str = name, lbl: ctk.CTkLabel = pct_lbl) -> None:
                lbl.configure(text=f"{int(round(val))}%")
                self.obs.set_input_volume(n, val / 100.0)

            slider = ctk.CTkSlider(row, from_=0, to=100, progress_color="#76B900", button_color="#76B900", command=on_slide)
            slider.set(pct)
            slider.pack(side="left", fill="x", expand=True, padx=8)
            pct_lbl.pack(side="left", padx=4)

            st = {"muted": item["muted"]}
            btn = ctk.CTkButton(
                row, text="Muted" if st["muted"] else "On", width=64, height=26,
                fg_color="#7F1D1D" if st["muted"] else "#2E2E34", font=("Segoe UI", 11),
            )

            def on_mute(n: str = name, s: dict = st, b: ctk.CTkButton = btn) -> None:
                s["muted"] = not s["muted"]
                self.obs.set_input_mute(n, s["muted"])
                b.configure(text="Muted" if s["muted"] else "On", fg_color="#7F1D1D" if s["muted"] else "#2E2E34")

            btn.configure(command=on_mute)
            btn.pack(side="right", padx=10, pady=6)

    def _render_sources_list(self, scene_name: str, items: list[dict]) -> None:
        for c in self._sources_list_frame.winfo_children():
            c.destroy()
        video = [
            it for it in items
            if str(it.get("kind", "")) in _SOURCE_NAMES or "capture" in str(it.get("kind", "")).lower()
            if "audio" not in str(it.get("kind", "")).lower()
        ]
        if not video:
            ctk.CTkLabel(self._sources_list_frame, text="Nothing to show yet.", font=("Segoe UI", 11), text_color="#909090").pack(anchor="w", pady=4)
            return
        self._scene_name = scene_name
        self._scene_items = list(items)
        for item in video:
            row = ctk.CTkFrame(self._sources_list_frame, fg_color="#1A1A1D", corner_radius=8)
            row.pack(fill="x", pady=3)
            nice = _SOURCE_NAMES.get(str(item.get("kind", "")), item["name"])
            ctk.CTkLabel(row, text=nice, font=("Segoe UI", 12, "bold"), anchor="w").pack(side="left", padx=14, pady=8)
            sw_var = ctk.BooleanVar(value=item["enabled"])
            ctk.CTkSwitch(
                row, text="", variable=sw_var, progress_color="#76B900",
                command=lambda sid=item["id"], v=sw_var: self.obs.set_scene_item_enabled(self._scene_name, sid, v.get()),
            ).pack(side="right", padx=12, pady=6)

    def _on_toggle_follow_mouse(self) -> None:
        val = bool(self._follow_mouse_var.get())
        self.cfg.follow_mouse_monitor = val
        save_config(self.cfg)
        self.obs.set_follow_mouse_monitor(val)
        if val and self._scene_name and self.obs.status.connected:
            for item in self._scene_items:
                if item.get("kind") == "monitor_capture" and not item.get("enabled"):
                    self.obs.set_scene_item_enabled(self._scene_name, item["id"], True)
                    self.after(300, self.refresh_state)
                    break
        self.on_notify("Follow mouse", "On" if val else "Off")

    # ------------------------------------------------------------------ apply
    def _select_preset(self, preset) -> None:
        self._res_var.set(f"{preset.width}x{preset.height}")
        self._fps_var.set(str(preset.fps))
        enc = preset.encoder
        has_nv = "nvenc" in self._summary.get("encoder", "obs_nvenc").lower() or self._pc.vram_gb > 0
        if "nvenc" in enc and not has_nv:
            enc = "obs_x264"
        for label, ident in _CODECS.items():
            if ident == enc:
                self._enc_var.set(label)
        self._kbps_ent.delete(0, "end")
        self._kbps_ent.insert(0, str(preset.bitrate_kbps))
        self._apply_custom_quality(rate_control=preset.rate_control)

    def _apply_custom_quality(self, rate_control: str = "CBR") -> None:
        try:
            w, h = [int(x) for x in self._res_var.get().split("x")]
            fps = int(self._fps_var.get())
            kbps = int(float(self._kbps_ent.get().strip()))
        except ValueError:
            self.on_notify("Quality", "Bitrate must be a number, for example 10000")
            return
        kbps = max(1500, min(100000, kbps))
        enc = _CODECS.get(self._enc_var.get(), "obs_nvenc_h264_tex")
        rec_fmt = _CONTAINERS.get(self._fmt_var.get(), "hybrid_mp4")
        ab = int(self._ab_var.get())
        prev = dict(self._summary)
        ok, msg = apply_obs_quality_settings(
            w, h, fps, enc, 18, bitrate_kbps=kbps, mode=getattr(self.obs, "mode", None),
            rec_format=rec_fmt, rate_control=rate_control, nvenc_preset="p5", audio_bitrate=ab,
        )
        if not ok:
            self.on_notify("Quality", msg)
            return
        need_full = (
            (prev.get("width"), prev.get("height"), prev.get("fps")) != (w, h, fps)
            or str(prev.get("encoder")) != enc
            or str(prev.get("rec_format")) != rec_fmt
        )
        if self.obs.status.connected:
            if need_full:
                self.on_notify("Quality saved", "Restarting the capture engine to apply it…")
                self.obs.restart_obs()
            else:
                self.obs.restart_replay_buffer()
                self.on_notify("Quality saved", msg)
        else:
            self.on_notify("Quality saved", msg)
        self.refresh_state()
