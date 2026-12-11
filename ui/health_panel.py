"""1-Click Health Check Drawer verifying OBS, WebSocket, Smart_Replay_Mover.lua, MPC-HC, and Clips Folder."""

from __future__ import annotations

import os
import shutil
from pathlib import Path
from typing import Callable

import customtkinter as ctk

from config import (
    APP_DIR,
    BUNDLE_DIR,
    AppConfig,
    detect_embedded_obs_path,
    detect_obs_clips_dir,
    save_config,
)
from core.obs_client import OBSWebSocketClient, enable_obs_websocket_in_config
from core.obs_engine import get_engine_config_root


def _find_bundled(name: str) -> Path | None:
    for base in (APP_DIR, BUNDLE_DIR):
        p = base / name
        if p.is_file():
            return p
    return None


class HealthCheckPanel(ctk.CTkFrame):
    """Diagnostic & 1-click repair panel for OBS, WebSocket, Lua script, MPC-HC, and output path."""

    def __init__(
        self,
        master: ctk.CTkBaseClass,
        cfg: AppConfig,
        obs: OBSWebSocketClient,
        on_close: Callable[[], None],
        on_open_wizard: Callable[[], None],
        on_notify: Callable[[str, str], None],
    ) -> None:
        super().__init__(master, fg_color="#181818", corner_radius=0)
        self.cfg = cfg
        self.obs = obs
        self.on_close = on_close
        self.on_open_wizard = on_open_wizard
        self.on_notify = on_notify

        self._build_ui()

    def _build_ui(self) -> None:
        top = ctk.CTkFrame(self, fg_color="#242424", height=54, corner_radius=0)
        top.pack(fill="x")
        top.pack_propagate(False)
        ctk.CTkLabel(
            top, text="System Health Check", font=("Segoe UI", 15, "bold"), text_color="#FFFFFF"
        ).pack(side="left", padx=16)

        ctk.CTkButton(
            top, text="‹", width=30, height=30, fg_color="transparent", hover_color="#3A3A3A",
            font=("Segoe UI", 16), command=self.on_close,
        ).pack(side="right", padx=(2, 10))

        ctk.CTkButton(
            top, text="↻ Re-Check All", width=115, height=28, fg_color="#2E2E2E", hover_color="#3A3A3A",
            font=("Segoe UI", 11, "bold"), command=self.refresh_checks,
        ).pack(side="right", padx=6)

        self._body = ctk.CTkScrollableFrame(self, fg_color="transparent")
        self._body.pack(fill="both", expand=True, padx=14, pady=12)

    def refresh_checks(self) -> None:
        for c in self._body.winfo_children():
            c.destroy()

        is_embedded = getattr(self.cfg, "obs_mode", "embedded") == "embedded"
        emb_exe = detect_embedded_obs_path()
        if is_embedded and emb_exe:
            cfg_root = get_engine_config_root()
            scene_file = cfg_root / "basic" / "scenes" / "ClipVault.json" if cfg_root else None
            lua_ready = bool(scene_file and scene_file.is_file() and "obs_clipvault_bridge" in scene_file.read_text(encoding="utf-8", errors="ignore"))
            checks = [
                (
                    "Built-in Capture Engine (_engine/obs)",
                    True,
                    f"Ready (Self-contained portable OBS • no external install needed)",
                    "Repair",
                    self.on_open_wizard,
                ),
                (
                    "Capture Engine Process (Silent)",
                    self.obs.status.obs_running,
                    "Running silently in background ✓" if self.obs.status.obs_running else "Stopped — click Launch Engine",
                    "Launch Engine",
                    lambda: (self.obs.launch_obs(), self.after(1800, self.refresh_checks)),
                ),
                (
                    "Engine WebSocket Bridge",
                    self.obs.status.connected,
                    f"Connected on localhost:{self.cfg.obs_embedded_ws_port}"
                    if self.obs.status.connected
                    else "Waiting for engine socket...",
                    "Repair & Restart",
                    self._fix_embedded_config,
                ),
                (
                    "Bundled Lua Scripts (Auto-Loaded)",
                    lua_ready,
                    "SMC bridge script active inside engine"
                    if lua_ready
                    else "Portable scene config needs initialization",
                    "Repair Config",
                    self._fix_embedded_config,
                ),
            ]
            try:
                from core import audio_engine as _ae

                for _lbl, _ok, _detail in _ae.health_summary():
                    checks.append((_lbl, _ok, _detail, "Repair Config", self._fix_embedded_config))
            except Exception:
                pass
        else:
            appdata = Path(os.environ.get("APPDATA", ""))
            lua_dest = appdata / "obs-studio" / "scripts" / "Smart_Replay_Mover.lua"
            lua_registered = False
            scenes_dir = appdata / "obs-studio" / "basic" / "scenes"
            if scenes_dir.is_dir():
                for jf in scenes_dir.glob("*.json"):
                    try:
                        if "Smart_Replay_Mover.lua" in jf.read_text(encoding="utf-8", errors="ignore"):
                            lua_registered = True
                            break
                    except Exception:
                        pass

            checks = [
                (
                    "OBS Studio Installed",
                    Path(self.cfg.obs_path).is_file(),
                    self.cfg.obs_path if Path(self.cfg.obs_path).is_file() else "OBS Studio not found",
                    "Install OBS",
                    self.on_open_wizard,
                ),
                (
                    "OBS Process Running",
                    self.obs.status.obs_running,
                    "obs64.exe is running" if self.obs.status.obs_running else "OBS is currently closed",
                    "Launch OBS",
                    lambda: (self.obs.launch_obs(), self.after(1500, self.refresh_checks)),
                ),
                (
                    "OBS WebSocket Connected",
                    self.obs.status.connected,
                    f"Connected on port {self.cfg.obs_ws_port}"
                    if self.obs.status.connected
                    else "Disabled or waiting (needed for live OBS Mixer & Record)",
                    "Enable WebSocket",
                    self._fix_websocket,
                ),
                (
                    "Smart_Replay_Mover.lua Script",
                    lua_dest.is_file() or lua_registered,
                    f"Installed ({'active in OBS' if lua_registered else 'copy ready in OBS scripts'})"
                    if (lua_dest.is_file() or lua_registered)
                    else "Not found in OBS scripts folder",
                    "Install Script",
                    self._fix_lua_script,
                ),
            ]

        checks.extend([
            (
                "MPC-HC Hardware Video Player",
                Path(self.cfg.mpc_path).is_file(),
                self.cfg.mpc_path if Path(self.cfg.mpc_path).is_file() else "MPC-HC / K-Lite not found",
                "Install MPC-HC",
                self.on_open_wizard,
            ),
            (
                "OBS Clips Output Folder",
                Path(self.cfg.clips_dir).is_dir(),
                self.cfg.clips_dir if Path(self.cfg.clips_dir).is_dir() else "Folder missing",
                "Auto-Detect",
                self._fix_clips_dir,
            ),
        ])

        ok_count = sum(1 for _, ok, _, _, _ in checks if ok)
        banner = ctk.CTkFrame(self._body, fg_color="#212121", corner_radius=8)
        banner.pack(fill="x", pady=(0, 12))
        ctk.CTkLabel(
            banner,
            text=f"Status: {ok_count} / {len(checks)} Components Ready",
            font=("Segoe UI", 14, "bold"),
            text_color="#76B900" if ok_count == len(checks) else "#FBBF24",
        ).pack(anchor="w", padx=14, pady=12)

        for title, ok, detail, btn_txt, action in checks:
            card = ctk.CTkFrame(self._body, fg_color="#212121", corner_radius=8)
            card.pack(fill="x", pady=4)

            badge = ctk.CTkLabel(
                card,
                text="✓" if ok else "!",
                width=30,
                font=("Segoe UI", 14, "bold"),
                text_color="#76B900" if ok else "#FBBF24",
            )
            badge.pack(side="left", padx=(10, 4), pady=10)

            info = ctk.CTkFrame(card, fg_color="transparent")
            info.pack(side="left", fill="both", expand=True, pady=8)
            ctk.CTkLabel(info, text=title, font=("Segoe UI", 12, "bold"), anchor="w").pack(fill="x")
            ctk.CTkLabel(info, text=detail, font=("Segoe UI", 11), text_color="#A0A0A0", anchor="w").pack(fill="x")

            if not ok:
                ctk.CTkButton(
                    card,
                    text=btn_txt,
                    width=130,
                    height=30,
                    fg_color="#76B900",
                    hover_color="#5E9400",
                    text_color="#0E1703",
                    font=("Segoe UI", 11, "bold"),
                    command=action,
                ).pack(side="right", padx=12)
            else:
                ctk.CTkLabel(
                    card, text="Ready", font=("Segoe UI", 11, "bold"), text_color="#76B900"
                ).pack(side="right", padx=16)

    def _fix_embedded_config(self) -> None:
        ok, msg = self.obs.engine.ensure_portable_config(
            self.cfg.clips_dir, ws_port=self.cfg.obs_embedded_ws_port, reset_scenes=True
        )
        if ok:
            self.obs.restart_obs()
        self.on_notify("Embedded Engine", msg)
        self.after(2000, self.refresh_checks)

    def _fix_websocket(self) -> None:
        ok, msg = enable_obs_websocket_in_config()
        self.on_notify("OBS WebSocket", msg)
        self.after(500, self.refresh_checks)

    def _fix_lua_script(self) -> None:
        appdata = Path(os.environ.get("APPDATA", ""))
        dest_dir = appdata / "obs-studio" / "scripts"
        dest_dir.mkdir(parents=True, exist_ok=True)
        copied = False
        for fname in ("Smart_Replay_Mover.lua", "notification_sound.wav", "notification_sound_silent.wav"):
            src = _find_bundled(fname)
            if src:
                shutil.copy2(src, dest_dir / fname)
                copied = True
        if copied:
            self.clipboard_clear()
            self.clipboard_append(str(dest_dir / "Smart_Replay_Mover.lua"))
            os.startfile(str(dest_dir))
            self.on_notify("Smart Replay Mover", "Copied to OBS scripts folder! Add it in OBS → Tools → Scripts.")
        self.refresh_checks()

    def _fix_clips_dir(self) -> None:
        self.cfg.clips_dir = detect_obs_clips_dir()
        save_config(self.cfg)
        self.on_notify("Clips Folder", f"Detected: {self.cfg.clips_dir}")
        self.refresh_checks()
