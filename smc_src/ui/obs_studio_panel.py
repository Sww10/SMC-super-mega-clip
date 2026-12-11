"""OBS Control Drawer: Replay Buffer Duration, Audio Mixer, Scene Sources, and Smart Quality Advisor."""

from __future__ import annotations

import threading
from typing import Callable

import customtkinter as ctk

from config import AppConfig, save_config
from core.obs_client import OBSWebSocketClient
from core.obs_config import (
    PCProfile,
    QUALITY_PRESETS,
    apply_obs_quality_settings,
    detect_pc_profile,
    read_obs_settings_summary,
    update_obs_replay_duration,
)
from ui.apple_theme import HotkeyRecorder, iOSSwitch


class OBSStudioControlPanel(ctk.CTkFrame):
    """Manage OBS Replay duration, Audio Mixer, Capture sources, Mouse Monitor Follow, and Quality presets."""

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
    ) -> None:
        super().__init__(master, fg_color="#181818", corner_radius=0)
        self.obs = obs_client
        self.cfg = cfg
        self.on_close = on_close
        self.on_notify = on_notify
        self.on_hotkeys_updated = on_hotkeys_updated
        self.on_pause_hotkeys = on_pause_hotkeys
        self.on_resume_hotkeys = on_resume_hotkeys

        self._pc = PCProfile("Detecting GPU...", 0.0, 0.0, 4, "balanced", "Detecting hardware...")
        self._scene_name = ""
        self._scene_items: list[dict] = []
        self._build_ui()
        threading.Thread(target=self._detect_pc_async, daemon=True).start()

    def _build_ui(self) -> None:
        top = ctk.CTkFrame(self, fg_color="#242424", height=54, corner_radius=0)
        top.pack(fill="x")
        top.pack_propagate(False)

        ctk.CTkLabel(
            top,
            text="Capture, Audio Mixer & Quality",
            font=("Segoe UI", 15, "bold"),
            text_color="#FFFFFF",
        ).pack(side="left", padx=16)

        ctk.CTkButton(
            top,
            text="‹",
            width=30,
            height=30,
            fg_color="transparent",
            hover_color="#3A3A3A",
            font=("Segoe UI", 16),
            command=self.on_close,
        ).pack(side="right", padx=(2, 10))

        ctk.CTkButton(
            top,
            text="↻ Refresh Live",
            width=105,
            height=28,
            fg_color="#2E2E2E",
            hover_color="#3A3A3A",
            font=("Segoe UI", 11),
            command=self.refresh_state,
        ).pack(side="right", padx=6)

        self._scroll = ctk.CTkScrollableFrame(self, fg_color="transparent")
        self._scroll.pack(fill="both", expand=True, padx=14, pady=10)

        # 1) Replay Buffer Duration
        rb_card = ctk.CTkFrame(self._scroll, fg_color="#212121", corner_radius=8)
        rb_card.pack(fill="x", pady=(0, 10))
        ctk.CTkLabel(
            rb_card,
            text="1. Replay Buffer Duration (How far back OBS saves)",
            font=("Segoe UI", 13, "bold"),
            text_color="#F0F0F0",
        ).pack(anchor="w", padx=14, pady=(12, 4))

        self._rb_current_lbl = ctk.CTkLabel(
            rb_card, text="Current: --", font=("Segoe UI", 11), text_color="#76B900"
        )
        self._rb_current_lbl.pack(anchor="w", padx=14, pady=(0, 6))

        rb_pills = ctk.CTkFrame(rb_card, fg_color="transparent")
        rb_pills.pack(fill="x", padx=14, pady=(0, 8))
        for label, secs in [("30s", 30), ("1m", 60), ("2m", 120), ("3m", 180), ("5m", 300), ("10m", 600)]:
            ctk.CTkButton(
                rb_pills,
                text=label,
                width=54,
                height=28,
                fg_color="#2E2E2E",
                hover_color="#76B900",
                font=("Segoe UI", 11, "bold"),
                command=lambda s=secs: self._apply_replay_seconds(s),
            ).pack(side="left", padx=(0, 6))

        rb_custom = ctk.CTkFrame(rb_card, fg_color="transparent")
        rb_custom.pack(fill="x", padx=14, pady=(0, 12))
        ctk.CTkLabel(rb_custom, text="Custom (seconds):", font=("Segoe UI", 11), text_color="#CCCCCC").pack(
            side="left", padx=(0, 8)
        )
        self._ent_rb_sec = ctk.CTkEntry(
            rb_custom, width=90, height=28, fg_color="#171717", border_color="#353535"
        )
        self._ent_rb_sec.pack(side="left", padx=(0, 8))
        ctk.CTkButton(
            rb_custom,
            text="Apply Replay Time",
            width=135,
            height=28,
            fg_color="#76B900",
            hover_color="#5E9400",
            text_color="#0E1703",
            font=("Segoe UI", 11, "bold"),
            command=self._apply_custom_replay,
        ).pack(side="left", padx=(0, 8))
        ctk.CTkButton(
            rb_custom,
            text="↻ Restart Capture Engine",
            width=165,
            height=28,
            fg_color="#2E2E2E",
            hover_color="#3A3A3A",
            font=("Segoe UI", 11),
            command=self.obs.restart_obs,
        ).pack(side="right")

        # 2) OBS Audio Mixer
        aud_card = ctk.CTkFrame(self._scroll, fg_color="#212121", corner_radius=8)
        aud_card.pack(fill="x", pady=(0, 10))
        ctk.CTkLabel(
            aud_card,
            text="2. OBS Audio Mixer (Control Mic, Desktop, Game Audio)",
            font=("Segoe UI", 13, "bold"),
            text_color="#F0F0F0",
        ).pack(anchor="w", padx=14, pady=(12, 6))
        rn_row = ctk.CTkFrame(aud_card, fg_color="#1A1A1D", corner_radius=6)
        rn_row.pack(fill="x", padx=14, pady=(0, 6))
        self._rnnoise_var = ctk.BooleanVar(value=bool(getattr(self.cfg, "mic_noise_suppression", True)))

        def _toggle_rnnoise() -> None:
            val = bool(self._rnnoise_var.get())
            self.cfg.mic_noise_suppression = val
            save_config(self.cfg)
            self.obs.set_mic_noise_suppression(val)
            self.on_notify("Mic Noise Filter", "RNNoise AI Noise Suppression ON ✓" if val else "RNNoise Filter OFF")

        iOSSwitch(
            rn_row,
            text="🎙 AI Mic Noise Suppression (RNNoise — removes keyboard & fan noise)",
            variable=self._rnnoise_var,
            command=_toggle_rnnoise,
        ).pack(side="left", padx=10, pady=7)

        self._audio_list_frame = ctk.CTkFrame(aud_card, fg_color="transparent")
        self._audio_list_frame.pack(fill="x", padx=14, pady=(0, 10))

        # 3) OBS Capture / Image Sources
        src_card = ctk.CTkFrame(self._scroll, fg_color="#212121", corner_radius=8)
        src_card.pack(fill="x", pady=(0, 10))
        self._src_header_lbl = ctk.CTkLabel(
            src_card,
            text="3. Video & Capture Sources",
            font=("Segoe UI", 13, "bold"),
            text_color="#F0F0F0",
        )
        self._src_header_lbl.pack(anchor="w", padx=14, pady=(12, 6))

        mouse_row = ctk.CTkFrame(src_card, fg_color="#1A1A1D", corner_radius=6)
        mouse_row.pack(fill="x", padx=14, pady=(0, 8))
        self._follow_mouse_var = ctk.BooleanVar(value=bool(getattr(self.cfg, "follow_mouse_monitor", False)))
        iOSSwitch(
            mouse_row,
            text="Follow Mouse Across Monitors (Auto-switch Display Capture)",
            variable=self._follow_mouse_var,
            command=self._on_toggle_follow_mouse,
        ).pack(side="left", padx=10, pady=8)

        self._sources_list_frame = ctk.CTkFrame(src_card, fg_color="transparent")
        self._sources_list_frame.pack(fill="x", padx=14, pady=(0, 10))

        # 4) Smart Quality Presets & PC Hardware Advisor
        q_card = ctk.CTkFrame(self._scroll, fg_color="#212121", corner_radius=8)
        q_card.pack(fill="x", pady=(0, 12))
        ctk.CTkLabel(
            q_card,
            text="4. Recording Quality & Smart PC Advisor",
            font=("Segoe UI", 13, "bold"),
            text_color="#F0F0F0",
        ).pack(anchor="w", padx=14, pady=(12, 4))

        self._hw_lbl = ctk.CTkLabel(
            q_card,
            text="Detecting PC hardware...",
            font=("Segoe UI", 11),
            text_color="#76B900",
            justify="left",
            wraplength=760,
            anchor="w",
        )
        self._hw_lbl.pack(fill="x", padx=14, pady=(0, 8))

        self._preset_row = ctk.CTkFrame(q_card, fg_color="transparent")
        self._preset_row.pack(fill="x", padx=14, pady=(0, 8))
        self._render_preset_buttons()

        custom_row = ctk.CTkFrame(q_card, fg_color="#1A1A1A", corner_radius=6)
        custom_row.pack(fill="x", padx=14, pady=(4, 12))

        self._res_var = ctk.StringVar(value="1920x1080")
        ctk.CTkLabel(custom_row, text="Res:", font=("Segoe UI", 11)).pack(side="left", padx=(10, 4), pady=8)
        ctk.CTkOptionMenu(
            custom_row,
            variable=self._res_var,
            values=["1280x720", "1920x1080", "2560x1440", "3840x2160"],
            width=115,
            height=28,
            fg_color="#2E2E2E",
        ).pack(side="left", padx=4)

        self._fps_var = ctk.StringVar(value="60")
        ctk.CTkLabel(custom_row, text="FPS:", font=("Segoe UI", 11)).pack(side="left", padx=(8, 4))
        ctk.CTkOptionMenu(
            custom_row,
            variable=self._fps_var,
            values=["30", "60", "120"],
            width=70,
            height=28,
            fg_color="#2E2E2E",
        ).pack(side="left", padx=4)

        self._enc_var = ctk.StringVar(value="NVENC H.264")
        ctk.CTkLabel(custom_row, text="Codec:", font=("Segoe UI", 11)).pack(side="left", padx=(8, 4))
        ctk.CTkOptionMenu(
            custom_row,
            variable=self._enc_var,
            values=["NVENC H.264", "NVENC HEVC (H.265)", "NVENC AV1", "x264 (CPU)"],
            width=145,
            height=28,
            fg_color="#2E2E2E",
        ).pack(side="left", padx=4)

        self._cqp_var = ctk.StringVar(value="18")
        ctk.CTkLabel(custom_row, text="CQP:", font=("Segoe UI", 11)).pack(side="left", padx=(8, 4))
        ctk.CTkOptionMenu(
            custom_row,
            variable=self._cqp_var,
            values=["14", "16", "18", "20", "22", "25"],
            width=64,
            height=28,
            fg_color="#2E2E2E",
        ).pack(side="left", padx=4)

        ctk.CTkButton(
            custom_row,
            text="Apply & Reload Engine",
            width=165,
            height=28,
            fg_color="#76B900",
            hover_color="#5E9400",
            text_color="#0E1703",
            font=("Segoe UI", 11, "bold"),
            command=self._apply_custom_quality,
        ).pack(side="right", padx=10, pady=8)

        # Advanced Codec, Container Format & Bitrate Row
        adv_row = ctk.CTkFrame(q_card, fg_color="#1A1A1A", corner_radius=6)
        adv_row.pack(fill="x", padx=14, pady=(0, 12))

        self._fmt_var = ctk.StringVar(value="Hybrid MP4 (Fast+Safe)")
        ctk.CTkLabel(adv_row, text="Save As:", font=("Segoe UI", 11)).pack(side="left", padx=(10, 4), pady=8)
        ctk.CTkOptionMenu(
            adv_row,
            variable=self._fmt_var,
            values=["Hybrid MP4 (Fast+Safe)", "MKV (Crash Proof)", "MP4 (Standard)"],
            width=165,
            height=28,
            fg_color="#2E2E2E",
        ).pack(side="left", padx=4)

        self._rc_var = ctk.StringVar(value="CQP")
        ctk.CTkLabel(adv_row, text="Rate:", font=("Segoe UI", 11)).pack(side="left", padx=(8, 4))
        ctk.CTkOptionMenu(
            adv_row,
            variable=self._rc_var,
            values=["CQP", "CBR", "VBR"],
            width=72,
            height=28,
            fg_color="#2E2E2E",
        ).pack(side="left", padx=4)

        self._kbps_var = ctk.StringVar(value="20000")
        ctk.CTkLabel(adv_row, text="Kbps:", font=("Segoe UI", 11)).pack(side="left", padx=(8, 4))
        ctk.CTkOptionMenu(
            adv_row,
            variable=self._kbps_var,
            values=["8000", "12000", "16000", "20000", "30000", "50000"],
            width=82,
            height=28,
            fg_color="#2E2E2E",
        ).pack(side="left", padx=4)

        self._preset_nv_var = ctk.StringVar(value="p5")
        ctk.CTkLabel(adv_row, text="Speed:", font=("Segoe UI", 11)).pack(side="left", padx=(8, 4))
        ctk.CTkOptionMenu(
            adv_row,
            variable=self._preset_nv_var,
            values=["p4", "p5", "p6"],
            width=62,
            height=28,
            fg_color="#2E2E2E",
        ).pack(side="left", padx=4)

        self._ab_var = ctk.StringVar(value="192")
        ctk.CTkLabel(adv_row, text="Audio:", font=("Segoe UI", 11)).pack(side="left", padx=(8, 4))
        ctk.CTkOptionMenu(
            adv_row,
            variable=self._ab_var,
            values=["160", "192", "256", "320"],
            width=66,
            height=28,
            fg_color="#2E2E2E",
        ).pack(side="left", padx=4)

        # 5) Global Capture Hotkeys Card (Click-to-record interactive keybinds)
        hk_card = ctk.CTkFrame(self._scroll, fg_color="#212121", corner_radius=8)
        hk_card.pack(fill="x", pady=(0, 10))
        hk_hdr = ctk.CTkFrame(hk_card, fg_color="transparent")
        hk_hdr.pack(fill="x", padx=14, pady=(12, 6))
        ctk.CTkLabel(
            hk_hdr,
            text="5. Capture & Highlight Hotkeys (Click any button & press your keys)",
            font=("Segoe UI", 13, "bold"),
            text_color="#F0F0F0",
        ).pack(side="left")
        ctk.CTkButton(
            hk_hdr,
            text="Save Hotkeys",
            width=110,
            height=28,
            fg_color="#76B900",
            hover_color="#5E9400",
            text_color="#0E1703",
            font=("Segoe UI", 11, "bold"),
            command=self._save_hotkeys_from_panel,
        ).pack(side="right")

        hk_grid = ctk.CTkFrame(hk_card, fg_color="#1A1A1A", corner_radius=6)
        hk_grid.pack(fill="x", padx=14, pady=(0, 12))
        hk_grid.grid_columnconfigure(1, weight=1)
        hk_grid.grid_columnconfigure(3, weight=1)

        def _hk_field(r: int, c: int, lbl_txt: str, val: str) -> HotkeyRecorder:
            ctk.CTkLabel(hk_grid, text=lbl_txt, font=("Segoe UI", 11, "bold"), text_color="#CCCCCC", anchor="w").grid(
                row=r, column=c, sticky="w", padx=(12, 6), pady=6
            )
            rec = HotkeyRecorder(
                hk_grid,
                initial=val or "",
                width=165,
                height=28,
                on_change=lambda _hk: self._save_hotkeys_from_panel(silent=True),
                on_listen_start=self.on_pause_hotkeys,
                on_listen_end=self.on_resume_hotkeys,
            )
            rec.grid(row=r, column=c + 1, sticky="ew", padx=(0, 12), pady=6)
            return rec

        self._hk_overlay_ent = _hk_field(0, 0, "Overlay:", self.cfg.hotkey_overlay)
        self._hk_replay_ent = _hk_field(0, 2, "Save Replay:", self.cfg.hotkey_replay)
        self._hk_record_ent = _hk_field(1, 0, "Record:", getattr(self.cfg, "hotkey_record", "alt+r"))
        self._hk_reptog_ent = _hk_field(1, 2, "Toggle Replay:", getattr(self.cfg, "hotkey_replay_toggle", ""))
        self._hk_marker_ent = _hk_field(2, 0, "★ Highlight Marker:", getattr(self.cfg, "hotkey_marker", "alt+m"))

        self._status_lbl = ctk.CTkLabel(
            self._scroll, text="", font=("Segoe UI", 11, "bold"), text_color="#76B900"
        )
        self._status_lbl.pack(anchor="w", padx=4, pady=(0, 10))

    def _detect_pc_async(self) -> None:
        pc = detect_pc_profile()
        self._pc = pc
        hw_txt = (
            f"Detected PC: {pc.gpu_name}"
            + (f" ({pc.vram_gb}GB VRAM)" if pc.vram_gb > 0 else "")
            + f" • {pc.ram_gb}GB RAM • {pc.cpu_cores} Threads\n{pc.advice_text}"
        )
        try:
            self.after(0, lambda: (self._hw_lbl.configure(text=hw_txt), self._render_preset_buttons()))
        except Exception:
            pass

    def _render_preset_buttons(self) -> None:
        for c in self._preset_row.winfo_children():
            c.destroy()
        for key, preset in QUALITY_PRESETS.items():
            is_rec = key == self._pc.recommended_preset
            ctk.CTkButton(
                self._preset_row,
                text=("★ " if is_rec else "") + preset.label,
                height=32,
                fg_color="#2C4212" if is_rec else "#2E2E2E",
                hover_color="#76B900",
                border_width=1 if is_rec else 0,
                border_color="#76B900",
                font=("Segoe UI", 11, "bold"),
                command=lambda p=preset: self._select_preset(p),
            ).pack(side="left", padx=(0, 6))

    def refresh_state(self) -> None:
        summary = read_obs_settings_summary(mode=getattr(self.obs, "mode", None))
        secs = summary["replay_seconds"]
        self._rb_current_lbl.configure(
            text=f"[SMC Built-in Engine] Current Replay: {secs}s ({secs/60:.1f} min) • {summary['width']}x{summary['height']} @ {summary['fps']}fps"
        )
        self._ent_rb_sec.delete(0, "end")
        self._ent_rb_sec.insert(0, str(secs))
        self._res_var.set(f"{summary['width']}x{summary['height']}")
        self._fps_var.set(str(summary["fps"]))
        enc_low = str(summary.get("encoder", "")).lower()
        if "av1" in enc_low:
            self._enc_var.set("NVENC AV1")
        elif "hevc" in enc_low:
            self._enc_var.set("NVENC HEVC (H.265)")
        elif "nvenc" in enc_low:
            self._enc_var.set("NVENC H.264")
        else:
            self._enc_var.set("x264 (CPU)")
        self._cqp_var.set(str(summary["cqp"]))
        fmt_low = str(summary.get("rec_format", "hybrid_mp4")).lower()
        if fmt_low == "mkv":
            self._fmt_var.set("MKV (Crash Proof)")
        elif fmt_low == "mp4":
            self._fmt_var.set("MP4 (Standard)")
        else:
            self._fmt_var.set("Hybrid MP4 (Fast+Safe)")
        self._rc_var.set(str(summary.get("rate_control", "CQP")))
        self._kbps_var.set(str(summary.get("bitrate", 20000)))
        self._preset_nv_var.set(str(summary.get("preset2", "p5")))
        self._ab_var.set(str(summary.get("audio_bitrate", 192)))

        if not self.obs.status.connected:
            self._render_audio_list([])
            self._render_sources_list("", [])
            return

        self.obs.fetch_audio_inputs(lambda items: self.after(0, lambda: self._render_audio_list(items)))
        self.obs.fetch_scene_sources(
            lambda sc, items: self.after(0, lambda: self._render_sources_list(sc, items))
        )

    def _render_audio_list(self, items: list[dict]) -> None:
        for c in self._audio_list_frame.winfo_children():
            c.destroy()
        if not items:
            msg = (
                "Enable OBS WebSocket to control live OBS audio sources."
                if not self.obs.status.connected
                else "No active audio sources found in OBS."
            )
            ctk.CTkLabel(self._audio_list_frame, text=msg, font=("Segoe UI", 11), text_color="#909090").pack(
                anchor="w", pady=4
            )
            return

        for item in items:
            row = ctk.CTkFrame(self._audio_list_frame, fg_color="#1A1A1A", corner_radius=6)
            row.pack(fill="x", pady=3)
            name = item["name"]
            pct = int(round(item["volume_mul"] * 100))
            muted = item["muted"]

            ctk.CTkLabel(row, text=name, width=180, anchor="w", font=("Segoe UI", 12, "bold")).pack(
                side="left", padx=(12, 8), pady=7
            )

            pct_lbl = ctk.CTkLabel(row, text=f"{pct}%", width=42, font=("Segoe UI", 11), text_color="#A0A0A0")

            def on_slide(val: float, n: str = name, lbl: ctk.CTkLabel = pct_lbl) -> None:
                lbl.configure(text=f"{int(round(val))}%")
                self.obs.set_input_volume(n, val / 100.0)

            slider = ctk.CTkSlider(
                row, from_=0, to=100, progress_color="#76B900", button_color="#76B900", command=on_slide
            )
            slider.set(pct)
            slider.pack(side="left", fill="x", expand=True, padx=8)
            pct_lbl.pack(side="left", padx=4)

            mute_state = {"muted": muted}
            mute_btn = ctk.CTkButton(
                row,
                text="🔇 Muted" if muted else "🔊 Active",
                width=84,
                height=26,
                fg_color="#7F1D1D" if muted else "#2E2E2E",
                font=("Segoe UI", 11),
            )

            def on_mute(n: str = name, st: dict = mute_state, btn: ctk.CTkButton = mute_btn) -> None:
                st["muted"] = not st["muted"]
                self.obs.set_input_mute(n, st["muted"])
                btn.configure(
                    text="🔇 Muted" if st["muted"] else "🔊 Active",
                    fg_color="#7F1D1D" if st["muted"] else "#2E2E2E",
                )

            mute_btn.configure(command=on_mute)
            mute_btn.pack(side="right", padx=10, pady=6)

    def _render_sources_list(self, scene_name: str, items: list[dict]) -> None:
        for c in self._sources_list_frame.winfo_children():
            c.destroy()
        self._src_header_lbl.configure(
            text=f"3. Video & Capture Sources ({scene_name or 'Disconnected'})"
        )
        if not items:
            msg = (
                "Enable OBS WebSocket to toggle OBS capture/image sources."
                if not self.obs.status.connected
                else "No sources in current scene."
            )
            ctk.CTkLabel(self._sources_list_frame, text=msg, font=("Segoe UI", 11), text_color="#909090").pack(
                anchor="w", pady=4
            )
            return

        self._scene_name = scene_name
        self._scene_items = list(items)
        for item in items:
            row = ctk.CTkFrame(self._sources_list_frame, fg_color="#1A1A1A", corner_radius=6)
            row.pack(fill="x", pady=3)
            ctk.CTkLabel(
                row, text=item["name"], font=("Segoe UI", 12, "bold"), anchor="w"
            ).pack(side="left", padx=12, pady=7)
            ctk.CTkLabel(
                row, text=item["kind"], font=("Segoe UI", 10), text_color="#808080"
            ).pack(side="left", padx=6)

            sw_var = ctk.BooleanVar(value=item["enabled"])
            ctk.CTkSwitch(
                row,
                text="",
                variable=sw_var,
                progress_color="#76B900",
                command=lambda sid=item["id"], v=sw_var: self.obs.set_scene_item_enabled(
                    self._scene_name, sid, v.get()
                ),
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
        self.on_notify(
            "Mouse Monitor Follow",
            "Enabled — Display Capture follows your cursor across monitors ✓" if val else "Disabled",
        )

    def _apply_replay_seconds(self, secs: int) -> None:
        self._ent_rb_sec.delete(0, "end")
        self._ent_rb_sec.insert(0, str(secs))
        ok, msg = update_obs_replay_duration(secs)
        if ok and self.obs.status.obs_running:
            msg += " Click 'Restart OBS to Apply' for OBS to reload the buffer."
        self._status_lbl.configure(text=msg, text_color="#76B900" if ok else "#F87171")
        self.on_notify("OBS Replay Buffer", msg)
        self.refresh_state()

    def _apply_custom_replay(self) -> None:
        try:
            secs = int(self._ent_rb_sec.get().strip())
        except ValueError:
            self._status_lbl.configure(text="Enter a valid number of seconds.", text_color="#F87171")
            return
        self._apply_replay_seconds(secs)

    def _save_hotkeys_from_panel(self, silent: bool = False) -> None:
        self.cfg.hotkey_overlay = self._hk_overlay_ent.get().strip().lower() or "alt+z"
        self.cfg.hotkey_replay = self._hk_replay_ent.get().strip().lower()
        self.cfg.hotkey_record = self._hk_record_ent.get().strip().lower()
        self.cfg.hotkey_replay_toggle = self._hk_reptog_ent.get().strip().lower()
        self.cfg.hotkey_marker = self._hk_marker_ent.get().strip().lower()
        save_config(self.cfg)
        if self.on_hotkeys_updated:
            self.on_hotkeys_updated()
        self._status_lbl.configure(text="Hotkeys updated & active globally ✓", text_color="#76B900")
        if not silent:
            self.on_notify("Capture Hotkeys", "Global hotkeys updated ✓")

    def _select_preset(self, preset) -> None:
        self._res_var.set(f"{preset.width}x{preset.height}")
        self._fps_var.set(str(preset.fps))
        self._enc_var.set("NVENC H.264" if "nvenc" in preset.encoder else "x264 (CPU)")
        self._cqp_var.set(str(preset.cqp))
        self._kbps_var.set(str(preset.bitrate_kbps))
        self._apply_custom_quality()

    def _apply_custom_quality(self) -> None:
        w, h = [int(x) for x in self._res_var.get().split("x")]
        fps = int(self._fps_var.get())
        enc_choice = self._enc_var.get()
        if "AV1" in enc_choice:
            enc = "obs_nvenc_av1_tex"
        elif "HEVC" in enc_choice:
            enc = "obs_nvenc_hevc_tex"
        elif "NVENC" in enc_choice:
            enc = "obs_nvenc_h264_tex"
        else:
            enc = "obs_x264"
        cqp = int(self._cqp_var.get())
        fmt_choice = self._fmt_var.get()
        rec_fmt = "mkv" if "MKV" in fmt_choice else ("mp4" if "Standard" in fmt_choice else "hybrid_mp4")
        rc = self._rc_var.get()
        kbps = int(self._kbps_var.get())
        nv_p = self._preset_nv_var.get()
        ab = int(self._ab_var.get())
        ok, msg = apply_obs_quality_settings(
            w,
            h,
            fps,
            enc,
            cqp,
            bitrate_kbps=kbps,
            mode=getattr(self.obs, "mode", None),
            rec_format=rec_fmt,
            rate_control=rc,
            nvenc_preset=nv_p,
            audio_bitrate=ab,
        )
        if ok and self.obs.status.connected:
            self.obs.set_video_settings_live(w, h, fps)
        self._status_lbl.configure(text=msg, text_color="#76B900" if ok else "#F87171")
        self.on_notify("Capture Quality", msg)
        self.refresh_state()
