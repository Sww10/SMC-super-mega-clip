"""Google Drive page: uses the official "Google Drive for desktop" app, so users never touch API keys.

SMC copies each new clip into  My Drive / <folder> / <game> /  and Google's own app uploads it.
"""

from __future__ import annotations

import os
import subprocess
import webbrowser
from pathlib import Path
from tkinter import filedialog
from typing import Callable

import customtkinter as ctk

from config import AppConfig, save_config
from core.cloud_share import GoogleDriveClient, detect_google_drive_desktop_dir
from ui.apple_theme import iOSSwitch

_DOWNLOAD_URL = "https://www.google.com/drive/download/"


def _find_google_drive_exe() -> Path | None:
    for env_key in ("ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"):
        base = os.environ.get(env_key, "")
        if not base:
            continue
        root = Path(base) / "Google" / "Drive File Stream"
        if root.is_dir():
            for exe in root.rglob("GoogleDriveFS.exe"):
                return exe
    return None


class ShareSettingsPanel(ctk.CTkFrame):
    def __init__(
        self,
        master: ctk.CTkBaseClass,
        cfg: AppConfig,
        gdrive: GoogleDriveClient,
        on_close: Callable[[], None],
        on_modal_change: Callable[[bool], None],
        on_notify: Callable[[str, str], None],
    ) -> None:
        super().__init__(master, fg_color="#181818", corner_radius=0)
        self.cfg = cfg
        self.gdrive = gdrive
        self.on_close = on_close
        self.on_modal_change = on_modal_change
        self.on_notify = on_notify
        self._polling = False

        if not self.cfg.gdrive_local_sync_dir:
            detected = detect_google_drive_desktop_dir()
            if detected:
                self.cfg.gdrive_local_sync_dir = detected
                save_config(self.cfg)
        self._build_ui()

    # ------------------------------------------------------------------ layout
    def _build_ui(self) -> None:
        top = ctk.CTkFrame(self, fg_color="#242424", height=54, corner_radius=0)
        top.pack(fill="x")
        top.pack_propagate(False)
        ctk.CTkLabel(top, text="Google Drive", font=("Segoe UI", 15, "bold"), text_color="#FFFFFF").pack(
            side="left", padx=16
        )
        ctk.CTkButton(
            top, text="‹", width=30, height=30, fg_color="transparent", hover_color="#3A3A3A",
            font=("Segoe UI", 16), command=self.on_close,
        ).pack(side="right", padx=10)

        scroll = ctk.CTkScrollableFrame(self, fg_color="transparent")
        scroll.pack(fill="both", expand=True, padx=14, pady=10)

        # ---- status card
        card = ctk.CTkFrame(scroll, fg_color="#212121", corner_radius=12)
        card.pack(fill="x", pady=(0, 12))
        head = ctk.CTkFrame(card, fg_color="transparent")
        head.pack(fill="x", padx=18, pady=(16, 4))
        self._dot = ctk.CTkLabel(head, text="●", font=("Segoe UI", 16), text_color="#FBBF24", width=22)
        self._dot.pack(side="left")
        self._title_lbl = ctk.CTkLabel(head, text="", font=("Segoe UI", 15, "bold"), anchor="w")
        self._title_lbl.pack(side="left", padx=6)
        self._sub_lbl = ctk.CTkLabel(
            card, text="", font=("Segoe UI", 12), text_color="#A1A1AA", anchor="w", justify="left", wraplength=760
        )
        self._sub_lbl.pack(fill="x", padx=18, pady=(0, 10))
        self._btn_row = ctk.CTkFrame(card, fg_color="transparent")
        self._btn_row.pack(fill="x", padx=18, pady=(0, 16))

        # ---- options (enabled only when connected)
        self._opts = ctk.CTkFrame(scroll, fg_color="#212121", corner_radius=12)
        self._opts.pack(fill="x", pady=(0, 12))
        ctk.CTkLabel(
            self._opts, text="Automatic upload", font=("Segoe UI", 13, "bold"), text_color="#F5F5F7", anchor="w"
        ).pack(fill="x", padx=18, pady=(14, 6))

        self._var_auto = ctk.BooleanVar(value=self.cfg.gdrive_auto_upload)
        iOSSwitch(
            self._opts, text="Send every new clip to Google Drive", variable=self._var_auto, command=self._save_cfg
        ).pack(anchor="w", padx=18, pady=(0, 8))

        fr = ctk.CTkFrame(self._opts, fg_color="transparent")
        fr.pack(fill="x", padx=18, pady=(0, 8))
        ctk.CTkLabel(fr, text="Folder name in Drive", width=150, anchor="w", font=("Segoe UI", 12)).pack(side="left")
        self._ent_folder = ctk.CTkEntry(fr, height=30, fg_color="#171717", border_color="#353535", width=240)
        self._ent_folder.insert(0, self.cfg.gdrive_folder_name or "SMC")
        self._ent_folder.pack(side="left", padx=4)
        self._ent_folder.bind("<FocusOut>", lambda _e: self._save_cfg(quiet=True))
        self._ent_folder.bind("<Return>", lambda _e: self._save_cfg(quiet=True))

        self._var_del = ctk.BooleanVar(value=bool(getattr(self.cfg, "gdrive_delete_after_upload", False)))
        iOSSwitch(
            self._opts,
            text="Remove the clip from this PC after it is uploaded",
            variable=self._var_del,
            active_color="#EF4444",
            command=self._save_cfg,
        ).pack(anchor="w", padx=18, pady=(2, 0))
        ctk.CTkLabel(
            self._opts,
            text="Frees disk space. The clip will then only exist in Google Drive.",
            font=("Segoe UI", 10), text_color="#C98C8C", anchor="w",
        ).pack(fill="x", padx=70, pady=(0, 14))

        # ---- how it works
        how = ctk.CTkFrame(scroll, fg_color="#212121", corner_radius=12)
        how.pack(fill="x")
        ctk.CTkLabel(how, text="How it works", font=("Segoe UI", 13, "bold"), anchor="w").pack(
            fill="x", padx=18, pady=(14, 4)
        )
        ctk.CTkLabel(
            how,
            text=(
                "1.  Install Google Drive for desktop (free, made by Google) and sign in once.\n"
                "2.  SMC finds your Drive folder by itself.\n"
                "3.  New clips are copied to My Drive / " + (self.cfg.gdrive_folder_name or "SMC") + " / <game>, "
                "and Google's app uploads them.\n"
                "SMC never sees your Google password."
            ),
            font=("Segoe UI", 11), text_color="#A1A1AA", justify="left", anchor="w", wraplength=760,
        ).pack(fill="x", padx=18, pady=(0, 14))

        self.refresh_status()

    # ------------------------------------------------------------------ state
    def _clear_buttons(self) -> None:
        for c in self._btn_row.winfo_children():
            c.destroy()

    def _btn(self, text: str, cmd, primary: bool = False, width: int = 180) -> None:
        ctk.CTkButton(
            self._btn_row, text=text, width=width, height=34, command=cmd,
            fg_color="#76B900" if primary else "#2A2A31", hover_color="#5E9400" if primary else "#3A3A44",
            text_color="#0E1703" if primary else "#F5F5F7", font=("Segoe UI", 12, "bold" if primary else "normal"),
        ).pack(side="left", padx=(0, 8))

    def refresh_status(self) -> None:
        path = (self.cfg.gdrive_local_sync_dir or "").strip()
        connected = bool(path) and Path(path).is_dir()
        self._clear_buttons()
        if connected:
            self._dot.configure(text_color="#76B900")
            self._title_lbl.configure(text="Connected")
            self._sub_lbl.configure(text=f"Your Drive folder: {path}")
            self._btn("Open Drive folder", lambda: os.startfile(path), primary=True, width=150)
            self._btn("Change folder…", self._browse, width=130)
            self._btn("Re-check", self._recheck, width=100)
            self._set_opts_enabled(True)
            return
        self._set_opts_enabled(False)
        exe = _find_google_drive_exe()
        if exe:
            self._dot.configure(text_color="#FBBF24")
            self._title_lbl.configure(text="Almost there: sign in to Google Drive")
            self._sub_lbl.configure(
                text="Google Drive for desktop is installed. Open it and sign in. SMC will connect automatically."
            )
            self._btn("Open Google Drive", self._open_drive_app, primary=True, width=170)
        else:
            self._dot.configure(text_color="#F87171")
            self._title_lbl.configure(text="Not connected")
            self._sub_lbl.configure(
                text="Install Google Drive for desktop (free), sign in once, then come back here."
            )
            self._btn("Get Google Drive for desktop", lambda: webbrowser.open(_DOWNLOAD_URL), primary=True, width=230)
        self._btn("I installed it, check again", self._recheck, width=210)
        self._btn("Choose folder manually…", self._browse, width=190)

    def _set_opts_enabled(self, on: bool) -> None:
        def walk(w) -> None:
            for ch in w.winfo_children():
                try:
                    if isinstance(ch, (ctk.CTkEntry,)):
                        ch.configure(state="normal" if on else "disabled")
                except Exception:
                    pass
                walk(ch)

        walk(self._opts)
        try:
            self._opts.configure(fg_color="#212121" if on else "#1B1B1B")
        except Exception:
            pass

    # ------------------------------------------------------------------ actions
    def _open_drive_app(self) -> None:
        exe = _find_google_drive_exe()
        if exe:
            try:
                subprocess.Popen([str(exe)])
            except Exception:
                pass
        self._poll_for_drive(40)

    def _poll_for_drive(self, attempts: int) -> None:
        found = detect_google_drive_desktop_dir()
        if found:
            self.cfg.gdrive_local_sync_dir = found
            save_config(self.cfg)
            self.refresh_status()
            self.on_notify("Google Drive", "Connected")
            return
        if attempts > 0:
            self.after(2500, lambda: self._poll_for_drive(attempts - 1))

    def _recheck(self) -> None:
        found = detect_google_drive_desktop_dir()
        if found:
            self.cfg.gdrive_local_sync_dir = found
            save_config(self.cfg)
            self.on_notify("Google Drive", "Connected")
        else:
            self.on_notify("Google Drive", "Not found yet. Sign in to Google Drive for desktop first.")
        self.refresh_status()

    def _browse(self) -> None:
        self.on_modal_change(True)
        path = filedialog.askdirectory(title="Choose your Google Drive folder", initialdir=self.cfg.gdrive_local_sync_dir or "C:\\")
        self.on_modal_change(False)
        if path:
            self.cfg.gdrive_local_sync_dir = path
            save_config(self.cfg)
            self.refresh_status()

    def _save_cfg(self, quiet: bool = False) -> None:
        self.cfg.gdrive_folder_name = self._ent_folder.get().strip() or "SMC"
        self.cfg.gdrive_auto_upload = bool(self._var_auto.get())
        self.cfg.gdrive_delete_after_upload = bool(self._var_del.get())
        save_config(self.cfg)
        if not quiet:
            self.on_notify("Google Drive", "Saved")
