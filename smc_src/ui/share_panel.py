"""Google Drive Sync Drawer: 1-Click Google Drive Desktop (zero setup) + Browser OAuth Sign-In."""

from __future__ import annotations

import os
import subprocess
import threading
import webbrowser
from pathlib import Path
from tkinter import filedialog
from typing import Callable

import customtkinter as ctk

from config import AppConfig, save_config
from core.cloud_share import GoogleDriveClient, detect_google_drive_desktop_dir
from ui.apple_theme import iOSSwitch


def _find_google_drive_exe() -> Path | None:
    """Locate GoogleDriveFS.exe if Google Drive for Desktop is installed."""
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
    """Simple Google Drive sync via Google Drive Desktop (1-click sign-in) or OAuth."""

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
        self._adv_open = False

        if not self.cfg.gdrive_local_sync_dir:
            detected = detect_google_drive_desktop_dir()
            if detected:
                self.cfg.gdrive_local_sync_dir = detected
                save_config(self.cfg)

        self._build_ui()

    def _build_ui(self) -> None:
        top = ctk.CTkFrame(self, fg_color="#242424", height=54, corner_radius=0)
        top.pack(fill="x")
        top.pack_propagate(False)
        ctk.CTkLabel(
            top, text="Google Drive Sync", font=("Segoe UI", 15, "bold"), text_color="#FFFFFF"
        ).pack(side="left", padx=16)
        ctk.CTkButton(
            top, text="‹", width=30, height=30, fg_color="transparent", hover_color="#3A3A3A",
            font=("Segoe UI", 16), command=self.on_close,
        ).pack(side="right", padx=10)

        scroll = ctk.CTkScrollableFrame(self, fg_color="transparent")
        scroll.pack(fill="both", expand=True, padx=14, pady=10)

        # 1) Easiest Method: Official Google Drive for Desktop (Browser Sign-In inside Google's App, Zero API Setup!)
        local_card = ctk.CTkFrame(scroll, fg_color="#212121", corner_radius=8)
        local_card.pack(fill="x", pady=(0, 12))
        ctk.CTkLabel(
            local_card,
            text="1. Easiest: Sign in with Google Drive App (No JSON / No Setup)",
            font=("Segoe UI", 13, "bold"),
            text_color="#76B900",
        ).pack(anchor="w", padx=14, pady=(12, 4))

        self._gd_status_lbl = ctk.CTkLabel(
            local_card, text="Checking Google Drive...", font=("Segoe UI", 12, "bold"), text_color="#909090"
        )
        self._gd_status_lbl.pack(anchor="w", padx=14, pady=(0, 6))

        ctk.CTkLabel(
            local_card,
            text=(
                "3 Simple Steps:\n"
                "  1) Click 'Connect Google Drive (Browser Sign-In)' below — installs/opens Google Drive app.\n"
                "  2) Sign in with your Google account in the browser window that opens.\n"
                "  3) SMC detects your Drive automatically and uploads clips to My Drive/SMC/<Game>/."
            ),
            font=("Segoe UI", 11),
            text_color="#CCCCCC",
            justify="left",
            wraplength=760,
            anchor="w",
        ).pack(fill="x", padx=14, pady=(0, 10))

        easy_btns = ctk.CTkFrame(local_card, fg_color="transparent")
        easy_btns.pack(fill="x", padx=14, pady=(0, 8))
        self._btn_connect_gd = ctk.CTkButton(
            easy_btns,
            text="🌐 Connect Google Drive (Browser Sign-In)",
            width=270,
            height=34,
            fg_color="#76B900",
            hover_color="#5E9400",
            text_color="#0E1703",
            font=("Segoe UI", 12, "bold"),
            command=self._smart_connect_drive,
        )
        self._btn_connect_gd.pack(side="left", padx=(0, 8))
        ctk.CTkButton(
            easy_btns,
            text="⬇ Direct Download",
            width=140,
            height=34,
            fg_color="#2E2E2E",
            command=lambda: webbrowser.open("https://dl.google.com/drive-file-stream/GoogleDriveSetup.exe"),
        ).pack(side="left", padx=(0, 8))
        ctk.CTkButton(
            easy_btns,
            text="↻ Check Connection",
            width=145,
            height=34,
            fg_color="#2E2E2E",
            command=self._auto_detect_drive,
        ).pack(side="left")

        r_loc = ctk.CTkFrame(local_card, fg_color="transparent")
        r_loc.pack(fill="x", padx=14, pady=(2, 6))
        self._ent_local_drive = ctk.CTkEntry(
            r_loc, height=30, placeholder_text=r"e.g. G:\My Drive", fg_color="#171717", border_color="#353535"
        )
        self._ent_local_drive.insert(0, self.cfg.gdrive_local_sync_dir)
        self._ent_local_drive.pack(side="left", fill="x", expand=True, padx=(0, 6))
        ctk.CTkButton(r_loc, text="Browse", width=75, height=30, fg_color="#2E2E2E", command=self._browse_local_drive).pack(
            side="left", padx=(0, 6)
        )
        ctk.CTkButton(
            r_loc, text="Save", width=75, height=30, fg_color="#76B900", text_color="#0E1703", font=("Segoe UI", 11, "bold"), command=self._save_cfg
        ).pack(side="left")

        r_dir = ctk.CTkFrame(local_card, fg_color="transparent")
        r_dir.pack(fill="x", padx=14, pady=(2, 6))
        ctk.CTkLabel(r_dir, text="Folder Name in Drive:", width=145, anchor="w", font=("Segoe UI", 11)).pack(side="left")
        self._ent_gd_folder = ctk.CTkEntry(r_dir, height=28, fg_color="#171717", border_color="#353535")
        self._ent_gd_folder.insert(0, self.cfg.gdrive_folder_name)
        self._ent_gd_folder.pack(side="left", fill="x", expand=True, padx=4)

        self._var_gd_auto = ctk.BooleanVar(value=self.cfg.gdrive_auto_upload)
        iOSSwitch(
            local_card,
            text="Auto-upload/sync every new saved clip to Google Drive (<Folder>/<Game>/)",
            variable=self._var_gd_auto,
            command=self._save_cfg,
        ).pack(anchor="w", padx=14, pady=(4, 6))

        self._var_gd_del_local = ctk.BooleanVar(value=bool(getattr(self.cfg, "gdrive_delete_after_upload", False)))
        iOSSwitch(
            local_card,
            text="Delete clip from PC after Drive upload succeeds (Save disk space)",
            variable=self._var_gd_del_local,
            active_color="#EF4444",
            command=self._save_cfg,
        ).pack(anchor="w", padx=14, pady=(2, 12))

        # 2) Developer OAuth API (Advanced - requires Google Cloud credentials.json)
        gd = ctk.CTkFrame(scroll, fg_color="#212121", corner_radius=8)
        gd.pack(fill="x", pady=(0, 12))
        btn_row = ctk.CTkFrame(gd, fg_color="transparent")
        btn_row.pack(fill="x", padx=14, pady=10)
        ctk.CTkLabel(
            btn_row,
            text="Advanced: Direct OAuth API (Developers / Custom credentials.json)",
            font=("Segoe UI", 11, "bold"),
            text_color="#909090",
        ).pack(side="left")
        ctk.CTkButton(
            btn_row,
            text="Show / Hide ▾",
            width=105,
            height=28,
            fg_color="#2E2E2E",
            command=self._toggle_advanced,
        ).pack(side="right")

        self._adv_frame = ctk.CTkFrame(gd, fg_color="#181818", corner_radius=6)
        adv_oauth_btns = ctk.CTkFrame(self._adv_frame, fg_color="transparent")
        adv_oauth_btns.pack(fill="x", padx=12, pady=(10, 4))
        ctk.CTkButton(
            adv_oauth_btns,
            text="Sign in via OAuth",
            width=145,
            height=28,
            fg_color="#2E2E2E",
            hover_color="#76B900",
            font=("Segoe UI", 11, "bold"),
            command=self._connect_google,
        ).pack(side="left", padx=(0, 8))
        ctk.CTkButton(
            adv_oauth_btns,
            text="Sign Out OAuth",
            width=110,
            height=28,
            fg_color="#3A2222",
            hover_color="#7F1D1D",
            command=self._disconnect_google,
        ).pack(side="left")
        cid, csec = self.gdrive.get_client_ids()
        r_cid = ctk.CTkFrame(self._adv_frame, fg_color="transparent")
        r_cid.pack(fill="x", padx=12, pady=(10, 4))
        ctk.CTkLabel(r_cid, text="OAuth Client ID:", width=120, anchor="w", font=("Segoe UI", 11)).pack(side="left")
        self._ent_cid = ctk.CTkEntry(r_cid, height=28, fg_color="#121212", border_color="#353535")
        self._ent_cid.insert(0, cid)
        self._ent_cid.pack(side="left", fill="x", expand=True, padx=4)

        r_csec = ctk.CTkFrame(self._adv_frame, fg_color="transparent")
        r_csec.pack(fill="x", padx=12, pady=4)
        ctk.CTkLabel(r_csec, text="OAuth Secret:", width=120, anchor="w", font=("Segoe UI", 11)).pack(side="left")
        self._ent_csec = ctk.CTkEntry(r_csec, height=28, fg_color="#121212", border_color="#353535", show="*")
        self._ent_csec.insert(0, csec)
        self._ent_csec.pack(side="left", fill="x", expand=True, padx=4)

        adv_btns = ctk.CTkFrame(self._adv_frame, fg_color="transparent")
        adv_btns.pack(fill="x", padx=12, pady=(6, 10))
        ctk.CTkButton(
            adv_btns, text="Import credentials.json", width=160, height=28, fg_color="#2E2E2E", command=self._import_creds
        ).pack(side="left", padx=(0, 8))
        ctk.CTkButton(
            adv_btns,
            text="Google Cloud Console",
            width=155,
            height=28,
            fg_color="#2E2E2E",
            command=lambda: webbrowser.open("https://console.cloud.google.com/apis/credentials"),
        ).pack(side="left", padx=(0, 8))
        ctk.CTkButton(
            adv_btns, text="Save", width=70, height=28, fg_color="#76B900", text_color="#0E1703", command=self._save_cfg
        ).pack(side="right")

        self.refresh_status()

    def _toggle_advanced(self) -> None:
        self._adv_open = not self._adv_open
        if self._adv_open:
            self._adv_frame.pack(fill="x", padx=14, pady=(0, 12))
        else:
            self._adv_frame.pack_forget()

    def _smart_connect_drive(self) -> None:
        found = detect_google_drive_desktop_dir()
        if found:
            self._auto_detect_drive()
            return
        exe = _find_google_drive_exe()
        if exe and exe.is_file():
            self._gd_status_lbl.configure(
                text="Google Drive app opened — please sign in via your browser...",
                text_color="#FBBF24",
            )
            subprocess.Popen([str(exe)])
            self._poll_for_drive_mount(attempts=40)
            return
        self._install_google_drive()

    def _poll_for_drive_mount(self, attempts: int = 30) -> None:
        found = detect_google_drive_desktop_dir()
        if found:
            self._ent_local_drive.delete(0, "end")
            self._ent_local_drive.insert(0, found)
            self._save_cfg()
            self.on_notify("Google Drive ✓", f"Connected automatically: {found}")
            return
        if attempts > 0:
            self.after(2000, lambda: self._poll_for_drive_mount(attempts - 1))

    def _install_google_drive(self) -> None:
        self._gd_status_lbl.configure(text="Installing Google Drive app (or opening browser download)...", text_color="#FBBF24")

        def worker() -> None:
            ok = False
            try:
                proc = subprocess.run(
                    ["winget", "install", "--id", "Google.GoogleDrive", "-e", "--accept-package-agreements", "--accept-source-agreements"],
                    capture_output=True, text=True, timeout=180,
                )
                ok = proc.returncode == 0
            except Exception:
                ok = False
            if not ok:
                webbrowser.open("https://dl.google.com/drive-file-stream/GoogleDriveSetup.exe")
                msg = "Downloaded GoogleDriveSetup.exe — run it, sign in with Google, and SMC will link automatically!"
            else:
                exe = _find_google_drive_exe()
                if exe and exe.is_file():
                    subprocess.Popen([str(exe)])
                msg = "Google Drive installed! Complete Sign In in your browser."
            self.after(0, lambda: (self._poll_for_drive_mount(45), self.on_notify("Google Drive", msg)))

        threading.Thread(target=worker, daemon=True).start()

    def _auto_detect_drive(self) -> None:
        found = detect_google_drive_desktop_dir()
        if found:
            self._ent_local_drive.delete(0, "end")
            self._ent_local_drive.insert(0, found)
            self._save_cfg()
            self.on_notify("Google Drive", f"Detected: {found}")
        else:
            self.refresh_status()

    def refresh_status(self) -> None:
        if self.gdrive.is_connected():
            email = self.gdrive.get_account_email()
            self._gd_status_lbl.configure(text=f"✓ Signed in (OAuth): {email}", text_color="#76B900")
        elif self.cfg.gdrive_local_sync_dir and Path(self.cfg.gdrive_local_sync_dir).is_dir():
            self._gd_status_lbl.configure(
                text=f"✓ Connected & Ready: {self.cfg.gdrive_local_sync_dir}", text_color="#76B900"
            )
            self._btn_connect_gd.configure(text="✓ Google Drive Connected", fg_color="#2C4212", text_color="#B4F047")
        else:
            self._gd_status_lbl.configure(
                text="Not connected yet — click the green button below to connect via browser", text_color="#FBBF24"
            )
            self._btn_connect_gd.configure(
                text="🌐 Connect Google Drive (Browser Sign-In)", fg_color="#76B900", text_color="#0E1703"
            )

    def _browse_local_drive(self) -> None:
        self.on_modal_change(True)
        path = filedialog.askdirectory(initialdir=self._ent_local_drive.get() or "C:\\")
        self.on_modal_change(False)
        if path:
            self._ent_local_drive.delete(0, "end")
            self._ent_local_drive.insert(0, path)
            self._save_cfg()

    def _import_creds(self) -> None:
        self.on_modal_change(True)
        path = filedialog.askopenfilename(filetypes=[("JSON files", "*.json")])
        self.on_modal_change(False)
        if not path:
            return
        ok, msg = self.gdrive.import_credentials_json(Path(path))
        if ok:
            cid, csec = self.gdrive.get_client_ids()
            self._ent_cid.delete(0, "end")
            self._ent_cid.insert(0, cid)
            self._ent_csec.delete(0, "end")
            self._ent_csec.insert(0, csec)
        self.on_notify("Google Drive", msg)

    def _connect_google(self) -> None:
        cid = self._ent_cid.get().strip()
        csec = self._ent_csec.get().strip()
        if cid and csec:
            self.gdrive.save_client_credentials(cid, csec)
        if not self.gdrive.has_oauth_client():
            if not self._adv_open:
                self._toggle_advanced()
            self._gd_status_lbl.configure(
                text="Use 'Install Google Drive (1-Click)' above, or import credentials.json once.",
                text_color="#FBBF24",
            )
            return

        self._gd_status_lbl.configure(text="Opening Google Sign-In in browser...", text_color="#FBBF24")

        def worker() -> None:
            ok, msg = self.gdrive.connect_interactive()
            self.after(0, lambda: (self.refresh_status(), self.on_notify("Google Drive", msg)))

        threading.Thread(target=worker, daemon=True).start()

    def _disconnect_google(self) -> None:
        self.gdrive.disconnect()
        self.refresh_status()
        self.on_notify("Google Drive", "Signed out")

    def _save_cfg(self) -> None:
        cid = self._ent_cid.get().strip()
        csec = self._ent_csec.get().strip()
        if cid and csec:
            self.gdrive.save_client_credentials(cid, csec)
        self.cfg.gdrive_folder_name = self._ent_gd_folder.get().strip() or "SMC"
        self.cfg.gdrive_auto_upload = self._var_gd_auto.get()
        self.cfg.gdrive_delete_after_upload = bool(self._var_gd_del_local.get())
        self.cfg.gdrive_local_sync_dir = self._ent_local_drive.get().strip()
        save_config(self.cfg)
        self.refresh_status()
        self.on_notify("Google Drive", "Settings saved ✓")
