"""First-run Onboarding Preferences Wizard for SMC (zero external installs required)."""

from __future__ import annotations

from pathlib import Path
from tkinter import filedialog

import customtkinter as ctk

from config import (
    APP_DIR,
    AppConfig,
    _ensure_writable_dir,
    is_windows_startup_enabled,
    save_config,
    set_windows_startup,
)
from core.obs_config import (
    QUALITY_PRESETS,
    apply_capture_source_mode,
    apply_obs_quality_settings,
    detect_pc_profile,
    update_obs_replay_duration,
)
from core.win_integration import (
    is_explorer_open_with_registered,
    register_explorer_open_with,
    unregister_explorer_open_with,
)


class SetupWizardDialog(ctk.CTkToplevel):
    """Guides users on first launch through quality, capture mode, clips folder, and preferences."""

    def __init__(self, master: ctk.CTkBaseClass, cfg: AppConfig, on_done) -> None:
        super().__init__(master)
        self.cfg = cfg
        self.on_done = on_done

        self.title("SMC — Welcome Setup")
        self.geometry("720x660")
        self.configure(fg_color="#16161A")
        self.attributes("-topmost", True)
        self.grab_set()

        self._pc = detect_pc_profile()
        cur_quality = getattr(cfg, "quality_preset", "") or self._pc.recommended_preset
        if cur_quality not in QUALITY_PRESETS:
            cur_quality = self._pc.recommended_preset

        self._var_quality = ctk.StringVar(value=cur_quality)
        self._var_capture = ctk.StringVar(value=getattr(cfg, "capture_mode", "auto") or "auto")
        self._var_replay = ctk.IntVar(value=int(getattr(cfg, "replay_seconds", 60) or 60))
        self._var_follow_mouse = ctk.BooleanVar(value=bool(cfg.follow_mouse_monitor))
        self._var_autosort = ctk.BooleanVar(value=True if not cfg.setup_completed else bool(cfg.auto_sort_by_game))
        self._var_save_sound = ctk.BooleanVar(value=bool(cfg.ui_sounds))
        self._var_manual_lib = ctk.BooleanVar(value=(getattr(cfg, "clips_import_mode", "") == "manual_only"))
        self._var_explorer = ctk.BooleanVar(
            value=is_explorer_open_with_registered() if cfg.setup_completed else True
        )
        self._var_startup = ctk.BooleanVar(value=is_windows_startup_enabled())

        self._build_ui()

    def _build_ui(self) -> None:
        hdr = ctk.CTkFrame(self, fg_color="#202026", height=64, corner_radius=0)
        hdr.pack(fill="x")
        hdr.pack_propagate(False)
        ctk.CTkLabel(
            hdr,
            text="Welcome to SMC",
            font=("Segoe UI", 17, "bold"),
            text_color="#FFFFFF",
        ).pack(anchor="w", padx=18, pady=(10, 0))
        ctk.CTkLabel(
            hdr,
            text="Built-in capture engine & player are ready! Choose your recording & app preferences:",
            font=("Segoe UI", 11),
            text_color="#A1A1AA",
        ).pack(anchor="w", padx=18, pady=(0, 8))

        body = ctk.CTkScrollableFrame(self, fg_color="transparent")
        body.pack(fill="both", expand=True, padx=16, pady=10)

        # 1. Recording Quality
        c1 = ctk.CTkFrame(body, fg_color="#212126", corner_radius=10)
        c1.pack(fill="x", pady=(0, 10))
        ctk.CTkLabel(
            c1,
            text="1. Recording Quality",
            font=("Segoe UI", 13, "bold"),
            text_color="#F5F5F7",
        ).pack(anchor="w", padx=14, pady=(10, 2))
        ctk.CTkLabel(
            c1,
            text=f"Detected Hardware: {self._pc.gpu_name} • {self._pc.ram_gb}GB RAM — {self._pc.advice_text}",
            font=("Segoe UI", 11),
            text_color="#76B900",
            wraplength=640,
            justify="left",
        ).pack(anchor="w", padx=14, pady=(0, 8))

        q_grid = ctk.CTkFrame(c1, fg_color="transparent")
        q_grid.pack(fill="x", padx=14, pady=(0, 12))
        for key, preset in QUALITY_PRESETS.items():
            is_rec = key == self._pc.recommended_preset
            badge = " (Recommended ★)" if is_rec else ""
            rb = ctk.CTkRadioButton(
                q_grid,
                text=f"{preset.label}{badge}",
                variable=self._var_quality,
                value=key,
                font=("Segoe UI", 12, "bold" if is_rec else "normal"),
                fg_color="#76B900",
                hover_color="#5E9400",
            )
            rb.pack(anchor="w", pady=3)

        # 2. Capture Mode (Full Screen vs Game Only vs Auto)
        c2 = ctk.CTkFrame(body, fg_color="#212126", corner_radius=10)
        c2.pack(fill="x", pady=(0, 10))
        ctk.CTkLabel(
            c2,
            text="2. What Should SMC Capture?",
            font=("Segoe UI", 13, "bold"),
            text_color="#F5F5F7",
        ).pack(anchor="w", padx=14, pady=(10, 6))

        for val, title, desc in (
            (
                "auto",
                "Smart Auto (Game Capture + Full Screen) — Recommended ★",
                "Captures games at full FPS and also captures Desktop/apps seamlessly whenever no game is open.",
            ),
            (
                "screen",
                "Full Screen Only (Display Capture)",
                "Records everything on your screen (games + desktop + browser) while still smart-naming your games.",
            ),
            (
                "game",
                "Game Only (Game Capture)",
                "Records only fullscreen/borderless games cleanly without showing desktop apps.",
            ),
        ):
            row = ctk.CTkFrame(c2, fg_color="#1A1A1F", corner_radius=8)
            row.pack(fill="x", padx=14, pady=3)
            ctk.CTkRadioButton(
                row,
                text=title,
                variable=self._var_capture,
                value=val,
                font=("Segoe UI", 12, "bold"),
                fg_color="#76B900",
                hover_color="#5E9400",
            ).pack(anchor="w", padx=10, pady=(7, 1))
            ctk.CTkLabel(
                row,
                text=desc,
                font=("Segoe UI", 10),
                text_color="#A1A1AA",
            ).pack(anchor="w", padx=34, pady=(0, 7))

        ctk.CTkSwitch(
            c2,
            text="Follow mouse across monitors automatically (Multi-Monitor)",
            variable=self._var_follow_mouse,
            progress_color="#76B900",
            font=("Segoe UI", 12),
        ).pack(anchor="w", padx=14, pady=(8, 12))

        # 3. Replay Buffer & Folder
        c3 = ctk.CTkFrame(body, fg_color="#212126", corner_radius=10)
        c3.pack(fill="x", pady=(0, 10))
        ctk.CTkLabel(
            c3,
            text="3. Instant Replay Duration & Save Folder",
            font=("Segoe UI", 13, "bold"),
            text_color="#F5F5F7",
        ).pack(anchor="w", padx=14, pady=(10, 6))

        dur_row = ctk.CTkFrame(c3, fg_color="transparent")
        dur_row.pack(fill="x", padx=14, pady=(0, 8))
        ctk.CTkLabel(dur_row, text="Instant Replay Length:", font=("Segoe UI", 12)).pack(side="left", padx=(0, 10))
        for secs, lbl in ((30, "30s"), (60, "1 min"), (120, "2 min"), (180, "3 min"), (300, "5 min")):
            ctk.CTkRadioButton(
                dur_row,
                text=lbl,
                variable=self._var_replay,
                value=secs,
                width=74,
                font=("Segoe UI", 11, "bold"),
                fg_color="#76B900",
                hover_color="#5E9400",
            ).pack(side="left", padx=2)

        dir_row = ctk.CTkFrame(c3, fg_color="transparent")
        dir_row.pack(fill="x", padx=14, pady=(0, 12))
        ctk.CTkLabel(dir_row, text="Clips Folder:", font=("Segoe UI", 12), width=95, anchor="w").pack(side="left")
        self._ent_clips = ctk.CTkEntry(dir_row, height=30, fg_color="#141418", border_color="#353540")
        self._ent_clips.insert(0, self.cfg.clips_dir)
        self._ent_clips.pack(side="left", fill="x", expand=True, padx=6)
        ctk.CTkButton(
            dir_row, text="Browse", width=72, height=30, fg_color="#2E2E36", command=self._browse_dir
        ).pack(side="right")

        # 4. Organization & System Preferences
        c4 = ctk.CTkFrame(body, fg_color="#212126", corner_radius=10)
        c4.pack(fill="x", pady=(0, 6))
        ctk.CTkLabel(
            c4,
            text="4. Smart Organization, Audio & Windows Integration",
            font=("Segoe UI", 13, "bold"),
            text_color="#F5F5F7",
        ).pack(anchor="w", padx=14, pady=(10, 6))

        for var, txt in (
            (self._var_autosort, "Smart-detect games & name/sort clips automatically (even in Full Screen)"),
            (self._var_save_sound, "Play subtle chime sound when saving a clip"),
            (self._var_manual_lib, "Manual Library Mode (only show clips recorded or imported via SMC)"),
            (self._var_explorer, "Add '▶ Play Fullscreen in SMC' to Windows right-click menu"),
            (self._var_startup, "Start SMC automatically with Windows (quietly in System Tray)"),
        ):
            ctk.CTkSwitch(
                c4,
                text=txt,
                variable=var,
                progress_color="#76B900",
                font=("Segoe UI", 12),
            ).pack(anchor="w", padx=14, pady=5)
        ctk.CTkFrame(c4, height=6, fg_color="transparent").pack()

        footer = ctk.CTkFrame(self, fg_color="#202026", height=58, corner_radius=0)
        footer.pack(fill="x")
        footer.pack_propagate(False)

        ctk.CTkButton(
            footer,
            text="Save & Start SMC ✓",
            width=210,
            height=36,
            fg_color="#76B900",
            hover_color="#5E9400",
            text_color="#0E1703",
            font=("Segoe UI", 13, "bold"),
            command=self._finish,
        ).pack(side="right", padx=18, pady=11)

    def _browse_dir(self) -> None:
        chosen = filedialog.askdirectory(initialdir=self._ent_clips.get())
        if chosen:
            self._ent_clips.delete(0, "end")
            self._ent_clips.insert(0, chosen)

    def _finish(self) -> None:
        clips_dir = self._ent_clips.get().strip() or self.cfg.clips_dir
        if not _ensure_writable_dir(Path(clips_dir)):
            fallback = Path(APP_DIR) / "Clips"
            _ensure_writable_dir(fallback)
            clips_dir = str(fallback)
        q_key = self._var_quality.get()
        preset = QUALITY_PRESETS.get(q_key, QUALITY_PRESETS["high"])
        cap_mode = self._var_capture.get()
        rb_secs = int(self._var_replay.get() or 60)

        self.cfg.clips_dir = clips_dir
        self.cfg.quality_preset = q_key
        self.cfg.capture_mode = cap_mode
        self.cfg.replay_seconds = rb_secs
        self.cfg.follow_mouse_monitor = self._var_follow_mouse.get()
        self.cfg.auto_sort_by_game = self._var_autosort.get()
        self.cfg.ui_sounds = self._var_save_sound.get()
        self.cfg.clips_import_mode = "manual_only" if self._var_manual_lib.get() else "auto_folder"
        self.cfg.run_on_startup = self._var_startup.get()
        self.cfg.setup_completed = True

        set_windows_startup(self.cfg.run_on_startup)
        if self._var_explorer.get():
            register_explorer_open_with()
        else:
            unregister_explorer_open_with()

        apply_obs_quality_settings(
            width=preset.width,
            height=preset.height,
            fps=preset.fps,
            encoder=preset.encoder,
            cqp=preset.cqp,
            bitrate_kbps=preset.bitrate_kbps,
            mode="embedded",
        )
        update_obs_replay_duration(rb_secs, mode="embedded")
        apply_capture_source_mode(cap_mode, mode="embedded")
        save_config(self.cfg)

        self.on_done()
        self.destroy()
