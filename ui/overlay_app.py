"""Lightweight NVIDIA App (Alt+Z) Overlay with smooth in-place delete, fullscreen player, and Setup Wizard."""

from __future__ import annotations

import ctypes
import ctypes.wintypes
from collections import deque
import gc
import os
import queue
import shutil
import subprocess
import threading
import time
import tkinter as tk
from datetime import datetime
from pathlib import Path
from tkinter import filedialog, messagebox, simpledialog

import customtkinter as ctk
import pystray
from PIL import Image, ImageDraw

from config import (
    APP_DIR,
    APP_VERSION,
    AppConfig,
    detect_embedded_obs_path,
    is_windows_startup_enabled,
    load_config,
    normalize_replay_slots,
    save_config,
    set_windows_startup,
)
from core.cloud_share import GoogleDriveClient, sync_clip_to_local_drive
from core.event_watcher import OBSEventWatcher
from core.game_detector import clean_game_name, detect_active_game
from core.hotkey_manager import Win32HotkeyManager
from core.media_engine import (
    MP4_EXPORT_DIR,
    SCRUB_DIR,
    ClipInfo,
    compress_for_discord,
    convert_to_mp4,
    copy_file_to_clipboard,
    extract_hover_scrub_frames,
    find_keyframe_at_or_after,
    media_duration_sec,
    format_duration,
    format_size,
    get_storage_breakdown,
    is_video_file_ready,
    launch_in_mpc,
    merge_multiple_clips,
    probe_and_thumbnail,
    rename_clip_markers,
    save_meta_cache,
    scan_clips,
    set_clip_markers,
    trim_clip,
    wait_and_organize_clip,
)
from core.obs_client import OBSStatus, OBSWebSocketClient
from core.mic_gate import MicGate
from core.obs_config import apply_capture_source_mode, set_active_obs_mode, update_obs_replay_duration
from core.time_tracker import TimeTracker, format_hm
from core.ui_sounds import play_ui_sound
from core.updater import apply_update_package, check_for_updates
from core.win_integration import (
    send_to_recycle_bin,
    is_explorer_open_with_registered,
    open_windows_default_apps_settings,
    register_explorer_open_with,
    start_open_clip_listener,
    unregister_explorer_open_with,
)
from ui.apple_theme import (
    ACCENT,
    ACCENT_DARK_TEXT,
    ACCENT_HOVER,
    BG_BASE,
    BG_ELEVATED,
    BG_SIDEBAR,
    BG_SURFACE,
    BORDER_SUBTLE,
    HotkeyRecorder,
    SegmentedPillBar,
    SpotlightDialog,
    animate_alpha,
    animate_value,
    apply_win11_glass,
    iOSSwitch,
    lerp_color,
)
from ui.game_picker import GamePicker, matches_game
from ui.dropdown import ThemedDropdown
from ui.dialogs import ask_confirm, show_error
from ui.inline_player import InlinePlayerPanel, _suppress_lav_tray_icons
from ui.obs_studio_panel import OBSStudioControlPanel
from ui.setup_wizard import SetupWizardDialog
from ui.share_panel import ShareSettingsPanel
from ui import theme_engine
from ui.themes import THEMES, get_theme, mix, set_active_theme
from ui.toast import ToastNotification


_SPI_GETWORKAREA = 0x0030
_GCLP_HBRBACKGROUND = -10
_TASKBAR_MARGIN = 0

_BRUSH_CACHE: dict[int, int] = {}


def _set_dark_window_brush(hwnd: int, bgr_color: int = 0x00181818) -> None:
    """Assign a dark Win32 background brush so window resize/reveal never flashes white."""
    if not hwnd:
        return
    try:
        u32 = ctypes.windll.user32
        gdi32 = ctypes.windll.gdi32
        brush = _BRUSH_CACHE.get(bgr_color)
        if not brush:
            brush = int(gdi32.CreateSolidBrush(bgr_color))
            _BRUSH_CACHE[bgr_color] = brush
        if ctypes.sizeof(ctypes.c_void_p) == 8:
            u32.SetClassLongPtrW.restype = ctypes.c_void_p
            u32.SetClassLongPtrW(hwnd, _GCLP_HBRBACKGROUND, ctypes.c_void_p(brush))
        else:
            u32.SetClassLongW(hwnd, _GCLP_HBRBACKGROUND, brush)
    except Exception:
        pass


def _create_tray_icon_image() -> Image.Image:
    img = Image.new("RGBA", (64, 64), (33, 33, 33, 255))
    draw = ImageDraw.Draw(img)
    draw.rounded_rectangle([4, 4, 60, 60], radius=14, fill=(118, 185, 0, 255))
    draw.polygon([(24, 18), (48, 32), (24, 46)], fill=(14, 23, 3, 255))
    return img


class ClipVaultApp:
    """NVIDIA-exact Left-Docked Overlay with smooth in-place updates and friend-ready setup."""

    SIDEBAR_W = 365
    PAGE_SIZE = 18

    def __init__(self, start_minimized: bool = False, initial_clip: str = "") -> None:
        self.cfg: AppConfig = load_config()
        self._theme = set_active_theme(getattr(self.cfg, "theme_id", "nvidia_night"))
        try:
            theme_engine.install(self.root, get_theme)
        except Exception:
            pass
        ctk.set_appearance_mode(self._theme["mode"])
        ctk.set_default_color_theme("green")

        self.cfg.run_on_startup = is_windows_startup_enabled() or self.cfg.run_on_startup
        _suppress_lav_tray_icons()
        self.root = ctk.CTk()
        self.root.withdraw()
        self.root.title("SMC")
        self.root.configure(fg_color=self._theme["bg_base"])
        self.root.overrideredirect(True)
        self.root.attributes("-topmost", True)
        self._rnnoise_synced = False
        self._theme_cards: dict[str, ctk.CTkButton] = {}

        self._wa_left = 0
        self._wa_top = 0
        self._wa_w = self.root.winfo_screenwidth()
        self._wa_h = self.root.winfo_screenheight()
        self._sw = self._wa_w
        self._sh = self._wa_h
        self._dpi_sx = 1.0
        self._dpi_sy = 1.0
        self._update_work_area()
        self._expanded_w = min(self._wa_w - 32, self.SIDEBAR_W + 920)
        self._drawer_open = False
        self._active_drawer = "gallery"
        self._player_fullscreen = False
        self._pip_mode = False
        self._overlay_visible = not start_minimized
        self._modal_open = False
        self._active_ctx_menu: tk.Menu | None = None
        self._spotlight_dlg: SpotlightDialog | None = None
        self._gallery_wheel_handler = None
        self._gallery_cols = 3
        self._select_mode = False
        self._selected_paths: set[str] = set()
        self._collection_mode = "All"
        self._fav_set: set[str] = {str(p) for p in getattr(self.cfg, "favorites", [])}
        self._scrub_cimg_cache: dict[str, list[ctk.CTkImage]] = {}
        self._batch_render_job: str | None = None
        self._win_anim_token: dict = {}
        self._show_anim_token: dict = {}
        self._pill_anim_token: dict = {}
        self._stats_anim_token: dict = {}
        self._stor_anim_token: dict = {}
        self._curtain_job: str | None = None
        self._sidebar_rows: dict[str, ctk.CTkBaseClass] = {}
        self._sidebar_pill: ctk.CTkFrame | None = None
        self._pulse_rec = False
        self._pulse_rep = False
        self._pulse_phase = 0
        self._pulse_job: str | None = None

        self._clips: list[ClipInfo] = []
        self._last_clips_sig: tuple[tuple[str, float], ...] = ()
        self._last_obs_sig: tuple | None = None
        self._gallery_dirty = True
        self._current_page = 0
        self._page_size = int(getattr(self.cfg, "clips_per_page", 12) or 12)
        if self._page_size <= 0 or self._page_size > 24:
            self._page_size = 12  # a huge page makes scrolling tear; keep it light
        self._carousel_idx = 0
        self._live_tooltips: set = set()
        self._carousel_img: ctk.CTkImage | None = None
        self._thumb_cache: dict[tuple[str, float], ctk.CTkImage] = {}

        # Track rendered cards for zero-flicker in-place delete & thumbnail updates
        # Each item: (clip_path_str, card_frame, thumb_btn, meta_dur_lbl, cimg_ref_or_none)
        self._rendered_cards: list[dict] = []

        self._prev_mouse_down = False
        self._click_poll_id: str | None = None
        self._probe_running = False
        self._ui_queue: queue.SimpleQueue = queue.SimpleQueue()
        self._stopping = False
        self._open_ipc_sock = None
        self._initial_clip = initial_clip
        self._pending_markers: list[float] = []
        self._rec_started_at: float | None = None

        self.toast = ToastNotification(self.root)
        self.toast.set_anchor(self._toast_anchor)
        self.hotkeys = Win32HotkeyManager()
        self.gdrive = GoogleDriveClient()
        set_active_obs_mode(self.cfg.obs_mode)
        self.obs = OBSWebSocketClient(
            host=self.cfg.obs_ws_host,
            port=self.cfg.obs_ws_port,
            password=self.cfg.obs_ws_password,
            obs_path=self.cfg.obs_path,
            mode=self.cfg.obs_mode,
            embedded_ws_port=self.cfg.obs_embedded_ws_port,
            clips_dir_fn=lambda: self.cfg.clips_dir,
            follow_mouse_monitor=self.cfg.follow_mouse_monitor,
            on_status_change=lambda st: self._post_ui(lambda s=st: self._update_obs_ui(s)),
        )
        self.tracker = TimeTracker(is_recording_fn=lambda: self.obs.status.is_recording)
        self.tracker.enabled = self.cfg.track_pc_time
        self.watcher = OBSEventWatcher(
            on_event=self._on_obs_bridge_event,
            clips_dir_fn=lambda: self.cfg.clips_dir,
        )

        self._apply_geometry()
        self._build_ui()
        if self._theme["id"] != "nvidia_night":
            self._apply_theme(self._theme["id"], save=False)
        else:
            try:
                self._drawer_frames["player"].apply_palette(self._theme)
            except Exception:
                pass
        self.root.update_idletasks()
        _set_dark_window_brush(self._root_hwnd(), 0x00161414)
        _set_dark_window_brush(self._container.winfo_id(), 0x001E1B1B)
        _set_dark_window_brush(self._sidebar.winfo_id(), 0x001E1B1B)
        _set_dark_window_brush(self._drawer.winfo_id(), 0x00161414)
        _set_dark_window_brush(self._drawer_frames["player"]._video_host.winfo_id(), 0x00050505)
        apply_win11_glass(self._root_hwnd(), rounded=True, backdrop="none")
        self.root.bind("<KeyPress>", self._on_key_press)

        self._save_lock = threading.Lock()
        self._save_queue: deque[int] = deque()
        self._save_fired: deque[tuple[list[int], float]] = deque()
        self._save_inflight = False
        self._save_fire_ts = 0.0
        self._sync_replay_buffer_length(restart=False)
        self._mic_gate = MicGate(self.obs, lambda: self.cfg.mic_mode, lambda: self.cfg.hotkey_mic_ptt)
        self._mic_gate.start()
        self._register_hotkeys()
        self._tray_icon: pystray.Icon | None = None
        self._start_tray()

        apply_capture_source_mode(getattr(self.cfg, "capture_mode", "screen"), mode=self.cfg.obs_mode)
        self.obs.start()
        self.tracker.start()
        self.watcher.start()

        self.refresh_clips()
        self._schedule_stats_refresh()
        self._drain_ui_queue()
        self.root.after(450, self._prewarm_gallery)
        self._open_ipc_sock = start_open_clip_listener(
            lambda fp: self._post_ui(lambda p=fp: self.open_external_clip_fullscreen(p))
        )
        # Clean up legacy hover-scrub frame cache in background to save disk space
        threading.Thread(
            target=lambda: shutil.rmtree(SCRUB_DIR, ignore_errors=True) if SCRUB_DIR.is_dir() else None,
            daemon=True,
        ).start()
        self._pending_update_info: dict | None = None
        self._schedule_periodic_update_check()

        if self._initial_clip and Path(self._initial_clip).is_file():
            self.root.after(150, lambda p=self._initial_clip: self.open_external_clip_fullscreen(p))
        elif start_minimized:
            self._overlay_visible = False
        else:
            self.show_overlay()

        # First-time Preferences Wizard (quality, Full Screen vs Game Only, folder, etc. — zero external installs)
        if not start_minimized and not self._initial_clip and not getattr(self.cfg, "setup_completed", False):
            self.root.after(350, self.open_setup_wizard)

    def _post_ui(self, fn) -> None:
        self._ui_queue.put(fn)

    def _drain_ui_queue(self) -> None:
        if self._stopping:
            return
        for _ in range(32):
            try:
                fn = self._ui_queue.get_nowait()
            except queue.Empty:
                break
            try:
                fn()
            except Exception:
                pass
        self.root.after(25, self._drain_ui_queue)

    def _pcfg(self, widget, **kw) -> None:
        """place() in CTk logical units. Raw tk place_configure ignores the Windows DPI scale, while the
        window itself (CTk geometry) is scaled - on a 125%/150% laptop that left a dead black strip."""
        s = float(getattr(self, "_ui_scale", 1.0) or 1.0)
        for k in ("x", "y", "width", "height"):
            v = kw.get(k)
            if isinstance(v, (int, float)) and not isinstance(v, bool):
                kw[k] = int(round(v * s))
        tk.Place.place_configure(widget, **kw)

    def _toast_anchor(self, w: int, h: int) -> tuple[int, int]:
        """Top-centre of the app window (also when it is full-screen); top-right corner of the
        screen when the app is hidden, so a toast never covers a game."""
        user32 = ctypes.windll.user32
        sw = user32.GetSystemMetrics(0)
        if self._overlay_visible:
            rc = ctypes.wintypes.RECT()
            hwnd = self._root_hwnd()
            if hwnd and user32.GetWindowRect(hwnd, ctypes.byref(rc)):
                return (rc.left + rc.right - w) // 2, rc.top + 28
        return sw - w - 24, 28

    def _root_hwnd(self) -> int:
        try:
            wid = self.root.winfo_id()
            parent = int(ctypes.windll.user32.GetParent(wid) or 0)
            return parent if parent else wid
        except Exception:
            return 0

    def _update_work_area(self) -> None:
        """Compute monitor work area excluding the Windows Taskbar, in Tk logical coordinates."""
        try:
            u32 = ctypes.windll.user32
            rc = ctypes.wintypes.RECT()
            u32.SystemParametersInfoW(_SPI_GETWORKAREA, 0, ctypes.byref(rc), 0)
            phys_w = max(1, int(u32.GetSystemMetrics(0)))
            phys_h = max(1, int(u32.GetSystemMetrics(1)))
            tk_sw = max(1, int(self.root.winfo_screenwidth()))
            tk_sh = max(1, int(self.root.winfo_screenheight()))
            sx = tk_sw / phys_w
            sy = tk_sh / phys_h
            self._dpi_sx = sx
            self._dpi_sy = sy
            self._sw = tk_sw
            self._sh = tk_sh
            self._wa_left = int(round(rc.left * sx))
            self._wa_top = int(round(rc.top * sy))
            try:
                scale = float(self.root._get_window_scaling()) or 1.0
            except Exception:
                scale = 1.0
            scale = max(0.5, scale)
            self._ui_scale = scale
            # CTk's geometry() multiplies width/height by its DPI scale, so sizes are kept in
            # CTk (logical) units. Without this a 125-150% laptop got a window 1.25-1.5x too big
            # (bottom bar pushed off screen, 70%+ of the width).
            self._wa_w = max(640, int(round((rc.right - rc.left) * sx / scale)))
            self._wa_h = max(480, int(round((rc.bottom - rc.top) * sy / scale)))
            want = self.SIDEBAR_W + 920
            share = int(self._wa_w * 0.66)  # never more than ~66% of the screen width...
            floor_w = self.SIDEBAR_W + 780  # ...unless the content would get too cramped (player toolbar needs ~780)
            self._expanded_w = max(640, min(want, max(share, floor_w), self._wa_w - 24))
        except Exception:
            pass

    def _current_width(self) -> int:
        if self._pip_mode:
            return 460
        if self._player_fullscreen:
            return self._wa_w
        return self._expanded_w if self._drawer_open else self.SIDEBAR_W

    def _current_height(self) -> int:
        if self._pip_mode:
            return 280
        # Sit flush right above the Windows Taskbar so bottom controls are always visible.
        return max(460, self._wa_h - _TASKBAR_MARGIN)

    def _apply_geometry(self) -> None:
        self._update_work_area()
        w, h = self._current_width(), self._current_height()
        if self._pip_mode:
            k = float(getattr(self, "_ui_scale", 1.0) or 1.0)
            x = self._wa_left + max(0, int((self._wa_w - w) * k) - 18)
            y = self._wa_top + max(0, int((self._wa_h - h) * k) - 18)
        else:
            x, y = self._wa_left, self._wa_top
        self.root.geometry(f"{w}x{h}+{x}+{y}")

    # ------------------------------------------------------------------ UI Build
    def _build_ui(self) -> None:
        self._container = ctk.CTkFrame(self.root, fg_color=BG_SIDEBAR, corner_radius=0)
        self._container.pack(fill="both", expand=True)

        self._sidebar = ctk.CTkFrame(
            self._container,
            width=self.SIDEBAR_W,
            fg_color=BG_SIDEBAR,
            corner_radius=0,
        )
        self._sidebar.pack_propagate(False)
        self._pcfg(self._sidebar, x=0, y=0, relwidth=1.0, relheight=1.0)
        self._build_sidebar()

        self._v_sep = ctk.CTkFrame(self._container, width=1, fg_color=BORDER_SUBTLE, corner_radius=0)
        self._drawer = ctk.CTkFrame(self._container, fg_color=BG_BASE, corner_radius=0)
        self._drawer_frames: dict[str, ctk.CTkFrame] = {
            "gallery": self._build_gallery_drawer(self._drawer),
            "player": InlinePlayerPanel(
                self._drawer,
                cfg=self.cfg,
                gdrive=self.gdrive,
                on_back=lambda: self._open_drawer("gallery"),
                on_clip_updated=self._on_clip_trimmed_updated,
                on_fullscreen_change=self._on_player_fullscreen,
                on_notify=self._notify_with_action,
                on_open_clip=self._open_clip_from_toast,
                on_navigate_clip=self._navigate_adjacent_clip,
                on_pip_change=self._on_player_pip,
            ),
            "stats": self._build_stats_drawer(self._drawer),
            "obs_mixer": OBSStudioControlPanel(
                self._drawer,
                obs_client=self.obs,
                cfg=self.cfg,
                on_close=self._close_drawer,
                on_notify=lambda t, m: self.toast.show(t, m),
                on_hotkeys_updated=self._register_hotkeys,
                on_pause_hotkeys=self.hotkeys.pause,
                on_resume_hotkeys=self.hotkeys.resume,
                on_open_settings=lambda: self._open_drawer("settings"),
            ),
            "share": ShareSettingsPanel(
                self._drawer,
                cfg=self.cfg,
                gdrive=self.gdrive,
                on_close=self._close_drawer,
                on_modal_change=lambda v: setattr(self, "_modal_open", v),
                on_notify=lambda t, m: self.toast.show(t, m),
            ),
            "settings": self._build_settings_drawer(self._drawer),
        }
        self._transition_curtain = ctk.CTkFrame(self._drawer, fg_color=BG_BASE, corner_radius=0)
        self._mounted_drawer_key: str | None = None
        self._build_status_bar()

    # ------------------------------------------------------------------ Top status bar (every page)
    STATUS_H = 40

    def _build_status_bar(self) -> None:
        """Always-visible strip: detected game, replay buffer, free disk, mic mode, primary save."""
        self._obs_status: OBSStatus | None = None
        self._disk_cache: tuple[float, int] = (0.0, -1)
        bar = ctk.CTkFrame(self._drawer, height=self.STATUS_H, fg_color=BG_SIDEBAR, corner_radius=0)
        bar.pack_propagate(False)
        self._status_bar = bar
        self._status_bar_shown = False

        def chip(parent) -> ctk.CTkLabel:
            lbl = ctk.CTkLabel(
                parent, text="", height=24, corner_radius=12, fg_color=BG_ELEVATED,
                text_color="#D4D4D8", font=("Segoe UI", 11, "bold"), padx=10,
            )
            lbl.pack(side="left", padx=(0, 6), pady=8)
            return lbl

        left = ctk.CTkFrame(bar, fg_color="transparent")
        left.pack(side="left", fill="y", padx=(12, 0))
        self._chip_game = chip(left)
        self._chip_buffer = chip(left)
        self._chip_disk = chip(left)
        self._chip_mic = chip(left)
        # click the mic pill to flip between "always on" and push-to-talk
        try:
            self._chip_mic.configure(cursor="hand2")
            self._chip_mic.bind("<Button-1>", lambda _e: self._toggle_mic_mode())
        except Exception:
            pass

        self._btn_top_save = ctk.CTkButton(
            bar, text="Save replay", width=150, height=26, corner_radius=13,
            fg_color=ACCENT, hover_color=ACCENT_HOVER, text_color=ACCENT_DARK_TEXT,
            font=("Segoe UI", 11, "bold"), command=self._save_primary_replay,
        )
        self._btn_top_save.pack(side="right", padx=12, pady=7)
        ctk.CTkFrame(self._drawer, height=1, fg_color=BORDER_SUBTLE, corner_radius=0)  # keeps z-order stable
        self._chip_left = left
        self._chips_in_order = [self._chip_game, self._chip_buffer, self._chip_disk, self._chip_mic]
        self._chips_shown: tuple = ()
        bar.bind("<Configure>", lambda _e: self._fit_status_chips())
        self._refresh_status_bar()

    def _fit_status_chips(self) -> None:
        """Narrow window: drop the least important pills (disk, game) so the Save button never gets squeezed."""
        try:
            bar = self._status_bar
            avail = bar.winfo_width() - self._btn_top_save.winfo_reqwidth() - 12 - 12 - 12 - 12
            if avail < 60:
                return
            chips = self._chips_in_order  # game, buffer, disk, mic
            widths = [c.winfo_reqwidth() + 6 for c in chips]
            keep = [True, True, True, True]
            for drop in (2, 0, 1):  # disk first, then game, then replay
                if sum(w for w, k in zip(widths, keep) if k) <= avail:
                    break
                keep[drop] = False
            shown = tuple(keep)
            if shown == self._chips_shown:
                return
            self._chips_shown = shown
            for c in chips:
                c.pack_forget()
            for c, k in zip(chips, keep):
                if k:
                    c.pack(side="left", padx=(0, 6), pady=8)
        except Exception:
            pass

    def _status_bar_visible(self) -> bool:
        return not (self._player_fullscreen or self._pip_mode)

    def _place_page(self, key: str) -> None:
        off = self.STATUS_H if self._status_bar_visible() else 0
        self._pcfg(
            self._drawer_frames[key], x=0, y=off, relx=0, rely=0, relwidth=1.0, relheight=1.0, height=-off, width=""
        )

    def _apply_status_bar_layout(self) -> None:
        show = self._status_bar_visible()
        if show:
            self._pcfg(self._status_bar, x=0, y=0, relwidth=1.0, height=self.STATUS_H, width="")
            self._status_bar.tkraise()
        else:
            self._status_bar.place_forget()
        self._status_bar_shown = show
        if self._mounted_drawer_key:
            self._place_page(self._mounted_drawer_key)
            if show:
                self._status_bar.tkraise()

    def _fmt_buffer_len(self) -> str:
        sec = int(getattr(self.cfg, "replay_seconds", 60) or 60)
        m, r = divmod(sec, 60)
        return f"{m}:{r:02d}" if m else f"{r}s"

    def _refresh_status_bar(self) -> None:
        if self._stopping:
            return
        try:
            # game (the audio engine keeps this fresh in the background)
            from core.game_detector import get_recent_detected_game

            name, _spec = get_recent_detected_game(max_age_sec=900.0)
            self._chip_game.configure(
                text=f"●  {name}" if name else "No game",
                text_color="#A3E635" if name else "#8E92A0",
            )

            # replay buffer
            st = self._obs_status
            if st is None or not st.obs_running:
                txt, col = "Replay · starting", "#FBBF24"
            elif not st.connected:
                txt, col = "Replay · connecting", "#FBBF24"
            elif st.is_replay_active:
                if not getattr(self, "_rb_len_checked", False):
                    self._rb_len_checked = True
                    try:
                        self.obs.ensure_replay_length(int(self.cfg.replay_seconds))
                    except Exception:
                        pass
                slots = self._enabled_slots()
                if len(slots) > 1:
                    txt = f"Replay · {len(slots)} buttons"
                else:
                    txt = f"Replay · {self._fmt_secs(slots[0]['seconds'])}"
                col = "#A3E635"
            elif st.last_error:
                txt, col = "Replay · failed", "#F87171"
            else:
                txt, col = "Replay · off", "#F87171"
            self._chip_buffer.configure(text=txt, text_color=col)

            # free disk (cached 30s)
            now = time.monotonic()
            if now - self._disk_cache[0] > 30.0 or self._disk_cache[1] < 0:
                try:
                    free = shutil.disk_usage(self.cfg.clips_dir or str(Path.home())).free
                except Exception:
                    free = -1
                self._disk_cache = (now, free)
            free = self._disk_cache[1]
            if free >= 0:
                gb = free / (1024 ** 3)
                low = gb < 20
                self._chip_disk.configure(
                    text=f"{'⚠ ' if low else ''}{gb:.0f} GB free",
                    text_color="#F87171" if low else "#D4D4D8",
                )
            else:
                self._chip_disk.configure(text="Disk ?", text_color="#8E92A0")

            self._chip_mic.configure(
                text=self._mic_mode_text(),
                text_color="#A3E635" if getattr(self.cfg, "mic_mode", "always") == "ptt" else "#D4D4D8",
            )
            self._btn_top_save.configure(text=self._primary_save_label())
        except Exception:
            pass

    def _mic_mode_text(self) -> str:
        if getattr(self.cfg, "mic_mode", "always") == "ptt":
            if not (self.cfg.hotkey_mic_ptt or "").strip():
                return "Mic · pick a key"
            return "Mic · Push-to-talk"
        return "Mic · Always"

    # -- instant replay slots (up to 5 "save the last N" buttons) ---------------------------
    @staticmethod
    def _fmt_secs(sec: int) -> str:
        sec = int(sec)
        h, rem = divmod(sec, 3600)
        m, r = divmod(rem, 60)
        if h:
            return f"{h}:{m:02d}:{r:02d}"
        return f"{m}:{r:02d}"

    def _replay_slots(self) -> list[dict]:
        self.cfg.replay_slots = normalize_replay_slots(getattr(self.cfg, "replay_slots", None))
        return self.cfg.replay_slots

    def _enabled_slots(self) -> list[dict]:
        out = [s for s in self._replay_slots() if s.get("enabled", True)]
        return out or [self._replay_slots()[0]]

    def _primary_index(self) -> int:
        """Position of the primary button among the enabled ones (the one the sidebar / top Save button use)."""
        for i, sl in enumerate(self._enabled_slots()):
            if sl.get("primary"):
                return i
        return 0

    def _primary_slot(self) -> dict:
        return self._enabled_slots()[self._primary_index()]

    def _refresh_replay_row(self) -> None:
        """Sidebar "Instant Replay" subtitle + top Save button follow the primary button's time and key."""
        try:
            slot = self._primary_slot()
            hk = (slot.get("hotkey") or "").upper().replace("+", " + ")
            extra = len(self._enabled_slots()) - 1
            self._row_rep_sub.configure(
                text=f"Last {self._fmt_secs(slot['seconds'])}" + (f" \u00b7 {hk}" if hk else "")
                + (f" \u00b7 +{extra} more" if extra > 0 else ""),
            )
            self._btn_top_save.configure(text=self._primary_save_label())
        except Exception:
            pass

    def _primary_save_label(self) -> str:
        slot = self._primary_slot()
        key = (slot.get("hotkey") or "").upper().replace("+", " + ")
        base = f"Save last {self._fmt_secs(slot['seconds'])}"
        return f"{base}   {key}" if key else base

    def _sync_replay_buffer_length(self, restart: bool = True) -> None:
        """The OBS buffer must be at least as long as the longest enabled slot."""
        need = max(int(s["seconds"]) for s in self._enabled_slots()) + 1  # +1s: OBS cuts on a keyframe
        if int(getattr(self.cfg, "replay_seconds", 0) or 0) != need:
            self.cfg.replay_seconds = need
            save_config(self.cfg)
            try:
                update_obs_replay_duration(need, mode=self.cfg.obs_mode)
            except Exception:
                pass
            if restart:
                try:
                    self.obs.restart_replay_buffer(need)
                except Exception:
                    pass

    def _save_replay_slot(self, idx: int = 0) -> None:
        """Queue a "save the last N" request. Several buttons can be pressed back to back (last 20 min AND
        last 1 min): each one becomes its own clip, and the replay buffer itself is never restarted."""
        slots = self._enabled_slots()
        slot = slots[min(idx, len(slots) - 1)]
        sec = int(slot["seconds"])
        if self.cfg.toast_notifications:
            self._post_ui(
                lambda: self.toast.show("Saving replay", f"Last {self._fmt_secs(sec)}", duration_ms=1500)
            )
        with self._save_lock:
            self._save_queue.append(sec)
        self._pump_save_queue()

    def _pump_save_queue(self) -> None:
        """One OBS save serves every request queued at that moment (last 20 min + last 1 min = ONE write; the
        shorter clips are cut from that file). The next save waits for OBS to report the previous one."""
        with self._save_lock:
            if not self._save_queue:
                return
            now = time.time()
            if self._save_inflight and (now - self._save_fire_ts) < 15.0:
                return
            if (now - self._save_fire_ts) < 1.1:
                wait_ms = int((1.1 - (now - self._save_fire_ts)) * 1000) + 30
            else:
                wait_ms = 0
                secs = sorted(set(self._save_queue), reverse=True)
                self._save_queue.clear()
                self._save_fired.append((secs, now))
                self._save_inflight = True
                self._save_fire_ts = now
        if wait_ms:
            self._post_ui(lambda: self.root.after(wait_ms, self._pump_save_queue))
            return
        self.obs.save_replay_buffer()
        self._post_ui(lambda: self.root.after(15500, self._pump_save_queue))  # safety net

    def _save_primary_replay(self) -> None:
        self._save_replay_slot(self._primary_index())

    def _take_pending_slot(self) -> list[int]:
        """OBS reported a finished replay: the "last N" lengths that were requested for it (longest first)."""
        with self._save_lock:
            self._save_inflight = False
            secs: list[int] = []
            while self._save_fired:
                lst, ts = self._save_fired.popleft()
                if time.time() - ts < 40.0:
                    secs = [int(x) for x in lst]
                    break
        self._post_ui(lambda: self.root.after(1150, self._pump_save_queue))
        return secs

    def _cut_last_seconds(self, src: Path, seconds: int, dest: Path) -> bool:
        """`_cut_once`, repeated while something else (the folder watcher's lock check, an antivirus) briefly
        holds the file. A single failed try used to leave an "8 s" clip at the full buffer length."""
        for _ in range(10):
            res = self._cut_once(src, seconds, dest)
            if res is not None:
                return res
            time.sleep(0.4)
        return False

    def _cut_once(self, src: Path, seconds: int, dest: Path) -> bool | None:
        """Write the last `seconds` of `src` to `dest` (all audio tracks kept, no re-encode). The cut sits on
        a keyframe at or after the exact point, so the clip is never longer than asked (off by <= ~1 s).
        True = cut, False = already short enough, None = failed (worth another try)."""
        try:
            dur = media_duration_sec(src)
            cut = dur - float(seconds)
            if dur <= 0:
                return None
            if cut <= max(0.15, seconds * 0.001):
                return False  # already as long as asked
            kf = find_keyframe_at_or_after(src, cut)
            start = kf if (kf is not None and kf - cut <= 3.0) else cut
            start = max(0.0, start)
            expected = dur - start
            ok, _msg = trim_clip(src, start, dur, dest)
            if ok and kf is not None:
                got = media_duration_sec(dest)
                if got > expected + 0.35:
                    # some containers fall back to the keyframe BEFORE the seek point: seek a little later
                    ok, _msg = trim_clip(src, start, dur, dest, seek_pad=0.6)
            if ok and dest.is_file() and dest.stat().st_size > 0:
                return True
            dest.unlink(missing_ok=True)
            return None
        except Exception:
            try:
                dest.unlink(missing_ok=True)
            except Exception:
                pass
            return None

    def _trim_replay_to_last(self, path: Path, seconds: int) -> Path:
        """Keep only the last N seconds of a freshly saved replay."""
        tmp = path.with_name(f"{path.stem}__slot{path.suffix}")
        if self._cut_last_seconds(path, seconds, tmp):
            # The gallery or an antivirus may be reading the new file right now: wait for it. Giving up
            # at once left the clip at its full length.
            for attempt in range(40):
                try:
                    os.replace(tmp, path)
                    break
                except OSError:
                    if attempt == 39:
                        tmp.unlink(missing_ok=True)
                    else:
                        time.sleep(0.25)
        else:
            tmp.unlink(missing_ok=True)
        return path

    def _derive_replay_clips(self, path: Path, seconds_list: list[int]) -> None:
        """Extra clips from the SAME saved file for the other buttons pressed together (e.g. the last 1 min)."""
        for sec in seconds_list:
            dest = path.with_name(f"{path.stem} [last {self._fmt_secs(sec).replace(':', '-')}]{path.suffix}")
            self._cut_last_seconds(path, sec, dest)  # the folder watcher shows it in the gallery

    # -- microphone gate --------------------------------------------------------------------
    def _set_mic_mode(self, mode: str, notify: bool = True) -> None:
        mode = "ptt" if mode == "ptt" else "always"
        self.cfg.mic_mode = mode
        save_config(self.cfg)
        if mode == "ptt" and not (self.cfg.hotkey_mic_ptt or "").strip():
            if notify:
                self.toast.show("Push-to-talk", "Choose a push-to-talk key in Settings > Microphone")
        elif notify:
            self.toast.show(
                "Microphone",
                "Mic is recorded only while push-to-talk is held." if mode == "ptt" else "Mic is always recorded.",
                duration_ms=2200,
            )
        self._refresh_status_bar()

    def _toggle_mic_mode(self) -> None:
        self._set_mic_mode("always" if self.cfg.mic_mode == "ptt" else "ptt")

    def _divider(self, parent: ctk.CTkFrame, padx: int = 16, pady: int = 6) -> None:
        ctk.CTkFrame(parent, height=1, fg_color="#343434", corner_radius=0).pack(
            fill="x", padx=padx, pady=pady
        )

    def _build_sidebar(self) -> None:
        hdr = ctk.CTkFrame(self._sidebar, height=54, fg_color="#2B2B2B", corner_radius=0)
        hdr.pack(fill="x")
        hdr.pack_propagate(False)

        ctk.CTkLabel(
            hdr,
            text="SMC",
            font=("Segoe UI", 16, "bold"),
            text_color="#FFFFFF",
        ).pack(side="left", padx=18)

        ctk.CTkButton(
            hdr,
            text="✕",
            width=34,
            height=34,
            fg_color="transparent",
            hover_color="#3A3A3A",
            text_color="#CCCCCC",
            font=("Segoe UI", 15),
            command=self.hide_overlay,
        ).pack(side="right", padx=(2, 10))

        ctk.CTkButton(
            hdr,
            text="⌘",
            width=32,
            height=30,
            fg_color="#32323A",
            hover_color="#40404B",
            text_color="#E5E7EB",
            font=("Segoe UI", 13, "bold"),
            corner_radius=8,
            command=self._open_spotlight,
        ).pack(side="right", padx=3)

        ctk.CTkButton(
            hdr,
            text="⚙",
            width=34,
            height=34,
            fg_color="transparent",
            hover_color="#3A3A3A",
            text_color="#CCCCCC",
            font=("Segoe UI", 16),
            command=lambda: self._toggle_drawer("settings"),
        ).pack(side="right", padx=2)

        self._btn_update_badge = ctk.CTkButton(
            hdr,
            text="✨ Update",
            width=74,
            height=26,
            fg_color="#76B900",
            hover_color="#5E9400",
            text_color="#0E1703",
            font=("Segoe UI", 11, "bold"),
            corner_radius=12,
            command=lambda: self._start_remote_update(self._pending_update_info) if self._pending_update_info else None,
        )

        self._row_gal_sub, _gal_btn, r_gal = self._make_menu_row(
            icon="🖼",
            title="Gallery",
            subtitle="Your clips",
            action_text="›",
            on_row_click=lambda: self._toggle_drawer("gallery"),
            on_action_click=lambda: self._toggle_drawer("gallery"),
        )
        self._sidebar_rows["gallery"] = r_gal

        # Latest-clips strip under the Gallery row (browse the newest clips with ‹ ›).
        car = ctk.CTkFrame(self._sidebar, fg_color="transparent", height=92)
        car.pack_propagate(False)
        car.pack(fill="x", padx=12, pady=(0, 6))

        ctk.CTkButton(
            car,
            text="‹",
            width=26,
            height=74,
            fg_color="transparent",
            hover_color="#2B2B2B",
            text_color="#A0A0A0",
            font=("Segoe UI", 18),
            command=lambda: self._shift_carousel(-1),
        ).pack(side="left", padx=(0, 4))

        self._carousel_btn = ctk.CTkButton(
            car,
            text="No clips yet",
            width=142,
            height=80,
            fg_color="#141414",
            hover_color="#2A2A2A",
            border_width=1,
            border_color="#343434",
            text_color="#808080",
            font=("Segoe UI", 11),
            command=self._open_carousel_clip,
        )
        self._carousel_btn.pack(side="left", padx=4)

        self._carousel_dur_lbl = ctk.CTkLabel(
            self._carousel_btn,
            text="",
            fg_color="#111111",
            text_color="#FFFFFF",
            font=("Segoe UI", 10, "bold"),
            padx=4,
            pady=0,
        )

        self._carousel_meta_lbl = ctk.CTkLabel(
            car,
            text="",
            font=("Segoe UI", 11),
            text_color="#A0A0A0",
            anchor="w",
            justify="left",
            wraplength=132,
        )
        self._carousel_meta_lbl.pack(side="left", fill="both", expand=True, padx=(6, 2))

        ctk.CTkButton(
            car,
            text="›",
            width=26,
            height=74,
            fg_color="transparent",
            hover_color="#2B2B2B",
            text_color="#A0A0A0",
            font=("Segoe UI", 18),
            command=lambda: self._shift_carousel(1),
        ).pack(side="right", padx=(4, 0))

        self._divider(self._sidebar, padx=16, pady=6)

        self._row_rec_sub, self._row_rec_btn, rec_row = self._make_menu_row(
            icon="⏺",
            title="Record",
            subtitle="Start / Stop recording",
            action_text="Start",
            on_row_click=self.obs.toggle_record,
            on_action_click=self.obs.toggle_record,
            with_pulse=True,
        )
        self._rec_pulse_canvas: tk.Canvas | None = getattr(rec_row, "_pulse_canvas", None)

        self._row_rep_sub, self._row_rep_btn, _rep_row = self._make_menu_row(
            icon="🔄",
            title="Instant Replay",
            subtitle="",
            action_text="Save",
            on_row_click=self._save_primary_replay,
            on_action_click=self._save_primary_replay,
            with_pulse=False,
        )
        self._rep_pulse_canvas: tk.Canvas | None = None

        self._divider(self._sidebar, padx=16, pady=8)

        self._row_mix_sub, _, r_mix = self._make_menu_row(
            icon="🎛",
            title="Capture, Audio & Quality",
            subtitle="",
            action_text="›",
            on_row_click=lambda: self._toggle_drawer("obs_mixer"),
            on_action_click=lambda: self._toggle_drawer("obs_mixer"),
        )
        self._sidebar_rows["obs_mixer"] = r_mix

        _, _, r_share = self._make_menu_row(
            icon="☁",
            title="Google Drive Sync",
            subtitle="Sign in & auto-organize clips",
            action_text="›",
            on_row_click=lambda: self._toggle_drawer("share"),
            on_action_click=lambda: self._toggle_drawer("share"),
        )
        self._sidebar_rows["share"] = r_share

        self._row_stats_sub, _, r_stats = self._make_menu_row(
            icon="📊",
            title="Statistics",
            subtitle="Screen time & storage",
            action_text="›",
            on_row_click=lambda: self._toggle_drawer("stats"),
            on_action_click=lambda: self._toggle_drawer("stats"),
        )
        self._sidebar_rows["stats"] = r_stats

        ctk.CTkFrame(self._sidebar, fg_color="transparent").pack(fill="both", expand=True)

        # Sliding vertical active indicator pill (#4)
        self._sidebar_pill = ctk.CTkFrame(
            self._sidebar, width=3, height=26, fg_color="#76B900", corner_radius=2
        )

    def _make_menu_row(
        self,
        icon: str,
        title: str,
        subtitle: str,
        action_text: str,
        on_row_click,
        on_action_click,
        with_pulse: bool = False,
    ) -> tuple[ctk.CTkLabel, ctk.CTkButton, ctk.CTkFrame]:
        row = ctk.CTkFrame(self._sidebar, height=56, fg_color="transparent", corner_radius=8)
        row.pack(fill="x", padx=10, pady=2)
        row.pack_propagate(False)

        def on_enter(_e=None) -> None:
            row.configure(fg_color="#28282E")

        def on_leave(_e=None) -> None:
            row.configure(fg_color="transparent")

        def on_press(_e=None) -> None:
            row.configure(fg_color="#32323A")

        def on_release(_e=None) -> None:
            row.configure(fg_color="#28282E")
            on_row_click()

        ico_lbl = ctk.CTkLabel(
            row, text=icon, width=32, font=("Segoe UI", 15), text_color="#CCCCCC"
        )
        ico_lbl.pack(side="left", padx=(8, 6))

        act_btn = ctk.CTkButton(
            row,
            text=action_text,
            width=64,
            height=28,
            fg_color="transparent",
            hover_color="#383842",
            text_color="#CCCCCC",
            font=("Segoe UI", 11, "bold"),
            command=on_action_click,
        )
        act_btn.pack(side="right", padx=(4, 8))

        if with_pulse:
            p_cv = tk.Canvas(row, width=16, height=16, bg=BG_SIDEBAR, highlightthickness=0, bd=0)
            setattr(row, "_pulse_canvas", p_cv)

        txt_box = ctk.CTkFrame(row, fg_color="transparent")
        txt_box.pack(side="left", fill="both", expand=True, pady=8)

        t_lbl = ctk.CTkLabel(
            txt_box, text=title, font=("Segoe UI", 13), text_color="#F0F0F0", anchor="w"
        )
        t_lbl.pack(fill="x")

        sub_lbl = ctk.CTkLabel(
            txt_box, text=subtitle, font=("Segoe UI", 11), text_color="#909090", anchor="w"
        )
        sub_lbl.pack(fill="x")

        for w in (row, ico_lbl, txt_box, t_lbl, sub_lbl):
            w.bind("<Enter>", on_enter)
            w.bind("<Leave>", on_leave)
            w.bind("<ButtonPress-1>", on_press)
            w.bind("<ButtonRelease-1>", on_release)

        return sub_lbl, act_btn, row

    # ------------------------------------------------------------------ Drawer & Fullscreen Control
    def _notify_with_action(
        self, title: str, msg: str, action_text: str = "", on_action=None, progress: float | None = None
    ) -> None:
        self.toast.show(
            title,
            msg,
            duration_ms=5200 if action_text else 3500,
            action_text=action_text,
            on_action=on_action,
            progress=progress,
        )

    def _open_clip_from_toast(self, clip: ClipInfo) -> None:
        if not self._overlay_visible:
            self.show_overlay()
        self._open_inline_player(clip)

    def _update_container_layout(self) -> None:
        self._apply_status_bar_layout()
        h = self._current_height()
        if self._pip_mode:
            self._v_sep.place_forget()
            self._drawer.configure(width=self._current_width(), height=h)
            self._pcfg(self._drawer, x=0, y=0, width="", relwidth=1.0, relheight=1.0)
            self._drawer.tkraise()
        elif self._player_fullscreen:
            self._v_sep.place_forget()
            self._drawer.configure(width=self._wa_w, height=h)
            self._pcfg(self._drawer, x=0, y=0, width="", relwidth=1.0, relheight=1.0)
            self._drawer.tkraise()
        elif self._drawer_open:
            w = self._current_width()
            dw = max(320, w - self.SIDEBAR_W - 1)
            self._pcfg(self._sidebar, x=0, y=0, width=self.SIDEBAR_W, relwidth="", relheight=1.0)
            self._v_sep.configure(width=1, height=h)
            self._pcfg(self._v_sep, x=self.SIDEBAR_W, y=0, width=1, relheight=1.0)
            self._drawer.configure(width=dw, height=h)
            self._pcfg(self._drawer, x=self.SIDEBAR_W + 1, y=0, width=dw, relwidth="", relheight=1.0)
            self._drawer.tkraise()
        else:
            self._v_sep.place_forget()
            self._drawer.place_forget()
            self._pcfg(self._sidebar, x=0, y=0, width="", relwidth=1.0, relheight=1.0)

    def _on_player_fullscreen(self, enabled: bool) -> None:
        self._win_anim_token["cancelled"] = True
        if enabled and self._pip_mode:
            self._pip_mode = False
        self._player_fullscreen = enabled
        w, h = self._current_width(), self._current_height()
        self.root.geometry(f"{w}x{h}+{self._wa_left}+{self._wa_top}")
        self._update_container_layout()
        self.root.update_idletasks()

    def _on_player_pip(self, enabled: bool) -> None:
        self._win_anim_token["cancelled"] = True
        if enabled and self._player_fullscreen:
            self._player_fullscreen = False
        self._pip_mode = enabled
        self._apply_geometry()
        self._update_container_layout()
        self._drawer_frames["player"].sync_resize_now()

    def _navigate_adjacent_clip(self, delta: int) -> None:
        items = self._get_filtered_clips() or list(self._clips)
        if not items:
            return
        cur = self._drawer_frames["player"]._clip
        if cur is None:
            self._open_inline_player(items[0])
            return
        cur_p = str(cur.path)
        idx = next((i for i, c in enumerate(items) if str(c.path) == cur_p), 0)
        nxt = items[(idx + delta) % len(items)]
        self._drawer_frames["player"].load_clip(nxt, auto_play=True)

    def _open_spotlight(self) -> None:
        if self._spotlight_dlg is not None and self._spotlight_dlg.winfo_exists():
            self._spotlight_dlg.close()
            self._spotlight_dlg = None
            return

        def search_entries(query: str) -> list[dict]:
            q = query.lower()
            commands = [
                {"icon": "🖼", "title": "Gallery", "subtitle": "Browse & trim clips", "action": lambda: self._open_drawer("gallery")},
                {"icon": "🎚", "title": "Capture, Audio & Quality", "subtitle": "Replay seconds, audio, presets", "action": lambda: self._open_drawer("obs_mixer")},
                {"icon": "☁", "title": "Google Drive Sync", "subtitle": "Connect Drive & auto-sync", "action": lambda: self._open_drawer("share")},
                {"icon": "📊", "title": "Statistics & Storage", "subtitle": "Screen Time & Disk cleanup", "action": lambda: self._open_drawer("stats")},
                {"icon": "⚙", "title": "Settings", "subtitle": "Hotkeys, folders & startup", "action": lambda: self._open_drawer("settings")},
                {"icon": "⚡", "title": "Save Instant Replay", "subtitle": "Save replay buffer now", "action": self._save_primary_replay},
                {"icon": "⏺", "title": "Record Start / Stop", "subtitle": "Toggle recording", "action": self.obs.toggle_record},
            ]
            out = []
            for cmd in commands:
                if not q or q in cmd["title"].lower() or q in cmd["subtitle"].lower():
                    out.append(cmd)
            for clip in self._clips:
                if not q or q in clip.name.lower() or q in clip.game.lower():
                    out.append(
                        {
                            "icon": "★" if self._is_favorite(clip) else "🎬",
                            "title": clip.name[:42],
                            "subtitle": f"{clip.game} • {format_duration(clip.duration_sec)}",
                            "action": lambda c=clip: self._open_inline_player(c),
                        }
                    )
                if len(out) >= 16:
                    break
            return out

        self._modal_open = True
        self._spotlight_dlg = SpotlightDialog(
            self.root,
            entries_fn=search_entries,
            on_close=lambda: setattr(self, "_modal_open", False),
        )

    def _toggle_drawer(self, key: str) -> None:
        if self._drawer_open and self._active_drawer == key:
            self._close_drawer()
        else:
            self._open_drawer(key)

    def _animate_sidebar_pill(self, key: str | None) -> None:
        if not self._sidebar_pill:
            return
        row_key = "gallery" if key == "player" else key
        target_row = self._sidebar_rows.get(row_key or "")
        if target_row is None or not self._drawer_open:
            self._sidebar_pill.place_forget()
            return
        ty = target_row.winfo_y() + max(0, (target_row.winfo_height() - 26) // 2)
        if not self._sidebar_pill.winfo_ismapped():
            self._sidebar_pill.place(x=4, y=ty)
            self._sidebar_pill.tkraise()
            return
        cur_y = self._sidebar_pill.winfo_y()
        animate_value(
            self._sidebar,
            float(cur_y),
            float(ty),
            duration_ms=145,
            on_step=lambda y: self._sidebar_pill.place_configure(x=4, y=int(round(y))),
            curve="spring",
            state_token=self._pill_anim_token,
        )

    def _animate_window_width(self, start_w: int, end_w: int, on_done=None, duration: int = 200) -> None:
        """Slide the window edge so the drawer is revealed/hidden smoothly instead of popping."""
        self._update_work_area()
        h = self._current_height()
        x, y = self._wa_left, self._wa_top

        def step(v: float) -> None:
            self.root.geometry(f"{int(round(v))}x{h}+{x}+{y}")

        def done() -> None:
            self._apply_geometry()
            if on_done:
                on_done()

        animate_value(
            self.root, float(start_w), float(end_w), duration,
            on_step=step, on_done=done, curve="quart", state_token=self._win_anim_token,
        )

    def _open_drawer(self, key: str) -> None:
        self._win_anim_token["cancelled"] = True
        if self._curtain_job is not None:
            try:
                self.root.after_cancel(self._curtain_job)
            except Exception:
                pass
            self._curtain_job = None

        prev_key = self._mounted_drawer_key
        if self._player_fullscreen and key != "player":
            self._drawer_frames["player"].set_fullscreen(False)
        if self._active_drawer == "player" and key != "player":
            self._drawer_frames["player"].stop_playback(hide_video=True, release_file=True)

        self._active_drawer = key
        # Cover drawer briefly with a solid dark curtain while 180+ CTk child HWNDs paint underneath
        use_curtain = self._drawer_open and prev_key != key
        if use_curtain:
            self._transition_curtain.place(relx=0, rely=0, relwidth=1, relheight=1)
            self._transition_curtain.tkraise()
            self.root.update_idletasks()

        if key == "gallery" and self._gallery_dirty:
            self._render_clips_grid()
        elif key == "obs_mixer":
            self._drawer_frames["obs_mixer"].refresh_state()
        elif key == "share":
            self._drawer_frames["share"].refresh_status()

        if self._mounted_drawer_key != key:
            self._place_page(key)
            if self._mounted_drawer_key and self._mounted_drawer_key in self._drawer_frames:
                self._drawer_frames[self._mounted_drawer_key].place_forget()
            self._mounted_drawer_key = key

        was_closed = not self._drawer_open
        slide = False
        if was_closed:
            self._drawer_open = True
            if self._pip_mode or self._player_fullscreen:
                self._apply_geometry()
                self._update_container_layout()
            else:
                # lay everything out for the final width first, then slide the window edge open
                self._update_work_area()
                self._update_container_layout()
                slide = True
        elif not (self._pip_mode or self._player_fullscreen):
            self._apply_geometry()  # restores full width if a close animation was interrupted

        self._drawer_frames[key].tkraise()
        if use_curtain:
            self._transition_curtain.tkraise()
        self.root.update_idletasks()
        self._animate_sidebar_pill(key)

        if key == "stats":
            self._refresh_stats_drawer()

        if use_curtain:
            def _drop_curtain() -> None:
                self._curtain_job = None
                self._transition_curtain.place_forget()

            self._curtain_job = self.root.after(95, _drop_curtain)
        elif slide:
            self._win_anim_token["cancelled"] = False
            self._animate_window_width(self.SIDEBAR_W, self._expanded_w)

    def _close_drawer(self) -> None:
        self._win_anim_token["cancelled"] = True
        if self._curtain_job is not None:
            try:
                self.root.after_cancel(self._curtain_job)
            except Exception:
                pass
            self._curtain_job = None
        if self._player_fullscreen:
            self._drawer_frames["player"].set_fullscreen(False)
        if not self._drawer_open:
            return
        if "player" in self._drawer_frames:
            self._drawer_frames["player"].stop_playback(hide_video=True, release_file=True)
        self._animate_sidebar_pill(None)
        self._transition_curtain.place_forget()
        if self._pip_mode:
            self._drawer_open = False
            self._apply_geometry()
            self._update_container_layout()
            self.root.update_idletasks()
            return

        def finish_close() -> None:
            self._drawer_open = False
            self._apply_geometry()
            self._update_container_layout()
            self.root.update_idletasks()

        # slide the window edge back to the sidebar, then switch layout (no popping)
        self._win_anim_token["cancelled"] = False
        self._animate_window_width(self.root.winfo_width(), self.SIDEBAR_W, on_done=finish_close, duration=170)

    # ------------------------------------------------------------------ Carousel
    def _shift_carousel(self, delta: int) -> None:
        if not self._clips:
            return
        self._carousel_idx = (self._carousel_idx + delta) % min(len(self._clips), 15)
        self._update_carousel()

    def _library_clips(self) -> list[ClipInfo]:
        """The one list every count uses: no temp edit outputs, no duplicate paths."""
        seen: set[str] = set()
        out: list[ClipInfo] = []
        for c in self._clips:
            if c.name.lower().endswith(("_tmp_trim", "_tri")):
                continue
            k = str(c.path).lower()
            if k in seen:
                continue
            seen.add(k)
            out.append(c)
        return out

    def _gallery_count_text(self, shown: int) -> str:
        lib = self._library_clips()
        n = len(lib)
        total = sum(int(getattr(c, "size_bytes", 0) or 0) for c in lib)
        if shown != n:
            return f"{shown} of {n} clips"
        return f"{n} clips · {format_size(total)}"

    def _library_summary(self) -> str:
        lib = self._library_clips()
        n = len(lib)
        if not n:
            return "No clips yet"
        total = sum(int(getattr(c, "size_bytes", 0) or 0) for c in lib)
        return f"{n} clip{'s' if n != 1 else ''} · {format_size(total)}"

    def _update_carousel(self) -> None:
        try:
            self._row_gal_sub.configure(text=self._library_summary())
        except Exception:
            pass
        if not self._clips:
            self._carousel_btn.configure(image=None, text="No clips yet")
            self._carousel_dur_lbl.place_forget()
            self._carousel_meta_lbl.configure(text="")
            return

        self._carousel_idx = min(self._carousel_idx, len(self._clips) - 1)
        clip = self._clips[self._carousel_idx]

        if clip.thumb_path and clip.thumb_path.is_file():
            try:
                pil_img = Image.open(clip.thumb_path)
                self._carousel_img = ctk.CTkImage(
                    light_image=pil_img, dark_image=pil_img, size=(136, 76)
                )
                self._carousel_btn.configure(image=self._carousel_img, text="")
            except Exception:
                self._carousel_btn.configure(image=None, text=clip.game)
        else:
            self._carousel_btn.configure(image=None, text=clip.game)

        dur = format_duration(clip.duration_sec) if clip.duration_sec > 0 else "--:--"
        self._carousel_dur_lbl.configure(text=dur)
        self._carousel_dur_lbl.place(x=6, y=6)
        self._carousel_meta_lbl.configure(text=f"{clip.game}\n{clip.name[:20]}")

    def _open_carousel_clip(self) -> None:
        if not self._clips:
            self._open_drawer("gallery")
            return
        clip = self._clips[min(self._carousel_idx, len(self._clips) - 1)]
        self._open_inline_player(clip)

    # ------------------------------------------------------------------ Gallery Drawer
    def _build_gallery_drawer(self, parent: ctk.CTkFrame) -> ctk.CTkFrame:
        frame = ctk.CTkFrame(parent, fg_color="transparent")

        top = ctk.CTkFrame(frame, fg_color=BG_SURFACE, height=54, corner_radius=0)
        top.pack(fill="x")
        top.pack_propagate(False)

        ctk.CTkLabel(
            top, text="Gallery", font=("Segoe UI", 15, "bold"), text_color="#F5F5F7"
        ).pack(side="left", padx=(16, 8))

        self._search_var = ctk.StringVar()
        self._search_var.trace_add("write", lambda *_: self._on_filter_changed())
        ctk.CTkEntry(
            top,
            textvariable=self._search_var,
            placeholder_text="Search clips or games... (Ctrl+K Spotlight)",
            width=225,
            height=30,
            corner_radius=8,
            fg_color=BG_BASE,
            border_color=BORDER_SUBTLE,
        ).pack(side="left", padx=6, pady=12)

        self._game_filter_var = ctk.StringVar(value="All Games")
        self._game_menu = GamePicker(
            top,
            variable=self._game_filter_var,
            get_clips=lambda: self._clips,
            on_change=self._on_filter_changed,
            width=170,
            height=30,
            corner_radius=8,
            fg_color=BG_ELEVATED,
            hover_color="#383840",
            text_color="#F5F5F7",
            font=("Segoe UI", 12, "bold"),
        )
        self._game_menu.pack(side="left", padx=4, pady=12)

        ctk.CTkButton(
            top,
            text="‹",
            width=30,
            height=30,
            fg_color="transparent",
            hover_color="#3A3A3A",
            font=("Segoe UI", 16),
            command=self._close_drawer,
        ).pack(side="right", padx=(2, 10))

        ctk.CTkButton(
            top,
            text="Import",
            width=62,
            height=28,
            fg_color=BG_ELEVATED,
            hover_color="#3A3A40",
            text_color="#D4D4D8",
            font=("Segoe UI", 11),
            command=self._import_clips_from_disk,
        ).pack(side="right", padx=3)

        ctk.CTkButton(
            top,
            text="Folder",
            width=58,
            height=28,
            fg_color=BG_ELEVATED,
            hover_color="#3A3A40",
            font=("Segoe UI", 11),
            command=self._open_clips_folder,
        ).pack(side="right", padx=3)

        self._btn_select_mode = ctk.CTkButton(
            top,
            text="Select",
            width=62,
            height=28,
            fg_color=BG_ELEVATED,
            hover_color="#3A3A40",
            font=("Segoe UI", 11, "bold"),
            command=self._toggle_select_mode,
        )
        self._btn_select_mode.pack(side="right", padx=3)

        ctk.CTkButton(
            top,
            text="↻",
            width=30,
            height=28,
            fg_color=BG_ELEVATED,
            hover_color="#3A3A40",
            command=lambda: self.refresh_clips(force=True),
        ).pack(side="right", padx=3)

        self._clips_count_lbl = ctk.CTkLabel(
            top, text="0 clips", font=("Segoe UI", 11), text_color="#A1A1AA"
        )
        self._clips_count_lbl.pack(side="right", padx=8)

        # Smart Collections + Apple Segmented Sort Bar (#14 & #19)
        sub_bar = ctk.CTkFrame(frame, fg_color=BG_BASE, height=40, corner_radius=0)
        sub_bar.pack(fill="x", padx=12, pady=(8, 4))
        sub_bar.pack_propagate(False)
        self._coll_bar = SegmentedPillBar(
            sub_bar,
            options=["All", "Today", "★ Marked", "★ Favorites", "Edited"],
            initial="All",
            on_change=self._on_collection_changed,
            height=30,
        )
        self._coll_bar.pack(side="left")

        self._sort_var = ctk.StringVar(value="Newest")
        self._sort_bar = ThemedDropdown(
            sub_bar,
            variable=self._sort_var,
            values=["Newest", "Largest", "Longest"],
            width=112,
            height=28,
            fg_color=BG_ELEVATED,
            font=("Segoe UI", 11),
            command=self._on_sort_changed,
        )
        self._sort_bar.pack(side="right", pady=1)
        ctk.CTkLabel(sub_bar, text="Sort", font=("Segoe UI", 11), text_color="#8E92A0").pack(
            side="right", padx=(0, 6)
        )

        # First-run Library Import Choice Banner (asks user whether to auto-load folder clips or import manually)
        self._import_prompt_card = ctk.CTkFrame(
            frame, fg_color="#1E242B", border_width=1, border_color="#38BDF8", corner_radius=8
        )
        ctk.CTkLabel(
            self._import_prompt_card,
            text="Do you want SMC to load your existing Videos/Clips folder automatically, or keep your library manual?",
            font=("Segoe UI", 11, "bold"),
            text_color="#F5F5F7",
            anchor="w",
        ).pack(side="left", padx=12, pady=8)
        ctk.CTkButton(
            self._import_prompt_card,
            text="✋ Manual Only",
            width=112,
            height=28,
            fg_color="#2A2A32",
            hover_color="#3B3B48",
            font=("Segoe UI", 11, "bold"),
            command=lambda: self._choose_import_mode("manual_only"),
        ).pack(side="right", padx=(4, 10), pady=8)
        ctk.CTkButton(
            self._import_prompt_card,
            text="📂 Auto-Load Folder",
            width=136,
            height=28,
            fg_color="#76B900",
            hover_color="#5E9400",
            text_color="#0E1703",
            font=("Segoe UI", 11, "bold"),
            command=lambda: self._choose_import_mode("auto_folder"),
        ).pack(side="right", padx=4, pady=8)
        if not getattr(self.cfg, "clips_import_mode", ""):
            self._import_prompt_card.pack(fill="x", padx=12, pady=(6, 0))

        self._clips_scroll = ctk.CTkScrollableFrame(frame, fg_color="transparent")
        self._clips_scroll.pack(fill="both", expand=True, padx=10, pady=(4, 4))
        for col in range(3):
            self._clips_scroll.grid_columnconfigure(col, weight=1, uniform="col")
        self._gallery_wheel_handler = self._install_smooth_scroll(self._clips_scroll, pixels_per_notch=110)
        self._bind_tree_event(self._clips_scroll._parent_canvas, "<Button-3>", self._show_gallery_bg_menu)
        self._clips_scroll.bind("<Button-3>", self._show_gallery_bg_menu)

        # Multi-Select Batch Action Bar (#11, hidden unless Select mode active)
        self._batch_bar = ctk.CTkFrame(frame, fg_color="#22252A", height=42, corner_radius=8)
        self._batch_lbl = ctk.CTkLabel(
            self._batch_bar, text="0 selected", font=("Segoe UI", 11, "bold"), text_color="#A3E635"
        )
        self._batch_lbl.pack(side="left", padx=12)
        ctk.CTkButton(
            self._batch_bar, text="Select All", width=80, height=26, fg_color=BG_ELEVATED,
            font=("Segoe UI", 11), command=self._select_all_visible,
        ).pack(side="left", padx=3)
        ctk.CTkButton(
            self._batch_bar, text="🎞 Merge MP4", width=102, height=26, fg_color="#76B900",
            hover_color="#5E9400", text_color="#0E1703", font=("Segoe UI", 11, "bold"),
            command=self._batch_merge_selected,
        ).pack(side="left", padx=4)
        ctk.CTkButton(
            self._batch_bar, text="☁ Drive All", width=86, height=26, fg_color=BG_ELEVATED,
            font=("Segoe UI", 11), command=self._batch_upload_selected,
        ).pack(side="left", padx=3)
        ctk.CTkButton(
            self._batch_bar, text="🗑 Delete", width=78, height=26, fg_color="#7F1D1D",
            hover_color="#B91C1C", font=("Segoe UI", 11, "bold"), command=self._batch_delete_selected,
        ).pack(side="right", padx=10)

        pager = ctk.CTkFrame(frame, fg_color=BG_SIDEBAR, height=42, corner_radius=0)
        pager.pack(fill="x")
        pager.pack_propagate(False)

        self._btn_prev_page = ctk.CTkButton(
            pager, text="‹ Prev", width=75, height=28, fg_color="#2E2E2E", command=lambda: self._change_page(-1)
        )
        self._btn_prev_page.pack(side="left", padx=14, pady=7)

        self._page_lbl = ctk.CTkLabel(
            pager, text="Page 1 / 1", font=("Segoe UI", 11), text_color="#CCCCCC"
        )
        self._page_lbl.pack(side="left", expand=True)

        self._btn_next_page = ctk.CTkButton(
            pager, text="Next ›", width=75, height=28, fg_color="#2E2E2E", command=lambda: self._change_page(1)
        )
        self._btn_next_page.pack(side="right", padx=(6, 14), pady=7)

        self._per_page_var = ctk.StringVar(value="All" if self._page_size == 0 else str(self._page_size))
        ThemedDropdown(
            pager,
            variable=self._per_page_var,
            values=["6", "9", "12", "18", "24"],
            width=76,
            height=28,
            fg_color="#2E2E2E",
            font=("Segoe UI", 11, "bold"),
            command=self._on_per_page_changed,
        ).pack(side="right", padx=(4, 6), pady=7)
        ctk.CTkLabel(
            pager, text="Per page:", font=("Segoe UI", 11), text_color="#909090"
        ).pack(side="right", padx=(6, 2))

        return frame

    def _on_per_page_changed(self, choice: str) -> None:
        val = int(choice) if choice.isdigit() else 12
        self._page_size = val
        self.cfg.clips_per_page = val
        save_config(self.cfg)
        self._current_page = 0
        self._render_clips_grid()

    def _effective_page_size(self, total: int) -> int:
        return max(1, min(24, self._page_size or 12))

    def _on_filter_changed(self) -> None:
        self._current_page = 0
        self._render_clips_grid()

    def _change_page(self, delta: int) -> None:
        self._current_page = max(0, self._current_page + delta)
        self._render_clips_grid()

    def _choose_import_mode(self, mode: str) -> None:
        self.cfg.clips_import_mode = mode
        save_config(self.cfg)
        try:
            self._import_prompt_card.pack_forget()
        except Exception:
            pass
        self.refresh_clips(force=True)
        self.toast.show(
            "Clip Library Mode",
            "Auto-loading clips folder ✓" if mode == "auto_folder" else "Manual mode: only imported & recorded clips shown ✓",
        )

    def _import_clips_from_disk(self) -> None:
        self._modal_open = True
        files = filedialog.askopenfilenames(
            title="Import Video Clips into SMC",
            filetypes=[("Video Files", "*.mp4 *.mkv *.mov *.avi *.flv *.ts *.webm"), ("All Files", "*.*")],
        )
        self._modal_open = False
        if not files:
            return
        cur = set(getattr(self.cfg, "imported_clips", []))
        added = 0
        for f in files:
            fp = str(Path(f).resolve())
            if fp not in cur:
                cur.add(fp)
                added += 1
        self.cfg.imported_clips = sorted(cur)
        if not self.cfg.clips_import_mode:
            self.cfg.clips_import_mode = "manual_only"
            try:
                self._import_prompt_card.pack_forget()
            except Exception:
                pass
        save_config(self.cfg)
        self.refresh_clips(force=True)
        if added:
            self.toast.show("Imported Clips ✓", f"Added {added} clip(s) to SMC")

    def open_external_clip_fullscreen(self, clip_path: str) -> None:
        """Open a video file from Windows Explorer right-click/default app directly in Fullscreen Player."""
        p = Path(clip_path)
        if not p.is_file():
            return
        st = p.stat()
        game = clean_game_name(p.parent.name, p.name)
        clip = probe_and_thumbnail(
            ClipInfo(path=p, name=p.stem, game=game, size_bytes=st.st_size, created_at=st.st_mtime)
        )
        save_meta_cache()
        if not self._overlay_visible:
            self.show_overlay()
        self._open_drawer("player")
        player = self._drawer_frames["player"]
        player.load_clip(clip, auto_play=True)
        player.set_fullscreen(True)

    def refresh_clips(self, force: bool = False) -> None:
        auto_folder = getattr(self.cfg, "clips_import_mode", "") != "manual_only"
        imported = list(getattr(self.cfg, "imported_clips", []))

        def worker() -> None:
            clips = scan_clips(
                self.cfg.clips_dir,
                auto_folder=auto_folder,
                imported_paths=imported,
                extra_folders=list(getattr(self.cfg, "library_folders", []) or []),
            )
            sig = tuple((str(c.path), c.created_at) for c in clips)
            if not force and sig == self._last_clips_sig:
                return
            self._post_ui(lambda: self._on_clips_loaded(clips, sig))
            self._start_background_probe(clips)

        threading.Thread(target=worker, daemon=True).start()

    def _start_background_probe(self, clips: list[ClipInfo]) -> None:
        missing = [c for c in clips if c.thumb_path is None][:60]
        if not missing or self._probe_running:
            return
        self._probe_running = True

        def probe_worker() -> None:
            updated: list[ClipInfo] = []
            try:
                for clip in missing:
                    probe_and_thumbnail(clip)
                    updated.append(clip)
                    if len(updated) >= 4:
                        batch = list(updated)
                        updated.clear()
                        save_meta_cache()
                        self._post_ui(lambda b=batch: self._update_cards_in_place(b))
                if updated:
                    save_meta_cache()
                    self._post_ui(lambda b=updated: self._update_cards_in_place(b))
            finally:
                self._probe_running = False

        threading.Thread(target=probe_worker, daemon=True).start()

    def _update_cards_in_place(self, updated_clips: list[ClipInfo]) -> None:
        """Update newly probed thumbnails/durations in-place without rebuilding any widgets."""
        self._update_carousel()
        if not (self._drawer_open and self._active_drawer == "gallery"):
            return

        by_path = {str(c.path): c for c in updated_clips}
        for item in self._rendered_cards:
            clip = by_path.get(item["path"])
            if not clip:
                continue
            dur_txt = format_duration(clip.duration_sec) if clip.duration_sec > 0 else "--:--"
            item["meta_lbl"].configure(text=format_size(clip.size_bytes))
            if item["has_thumb"] is False and clip.thumb_path and clip.thumb_path.is_file():
                try:
                    pil_img = Image.open(clip.thumb_path)
                    cimg = ctk.CTkImage(light_image=pil_img, dark_image=pil_img, size=(272, 153))
                    item["cimg"] = cimg
                    item["has_thumb"] = True
                    item["thumb_btn"].configure(image=cimg, text="")
                except Exception:
                    pass

    def _on_clips_loaded(
        self, clips: list[ClipInfo], sig: tuple[tuple[str, float], ...]
    ) -> None:
        self._last_clips_sig = sig
        self._clips = clips
        games = sorted({c.game for c in clips})
        self._game_menu.configure(values=["All Games"] + games)
        if self._game_filter_var.get() not in ["All Games", "Other apps"] + games:
            self._game_filter_var.set("All Games")
        self._update_carousel()
        self._gallery_dirty = True
        if self._drawer_open and self._active_drawer == "gallery":
            self._render_clips_grid()

    def _on_collection_changed(self, coll: str) -> None:
        self._collection_mode = coll
        self._current_page = 0
        self._render_clips_grid()

    def _on_sort_changed(self, mode: str) -> None:
        self._sort_var.set(mode)
        self._current_page = 0
        self._render_clips_grid()

    def _is_favorite(self, clip: ClipInfo) -> bool:
        return str(clip.path) in self._fav_set

    def _toggle_favorite(self, clip: ClipInfo) -> None:
        key = str(clip.path)
        if key in self._fav_set:
            self._fav_set.remove(key)
        else:
            self._fav_set.add(key)
        self.cfg.favorites = sorted(self._fav_set)
        save_config(self.cfg)
        self._render_clips_grid()

    def _toggle_select_mode(self) -> None:
        self._select_mode = not self._select_mode
        self._selected_paths.clear()
        if self._select_mode:
            self._btn_select_mode.configure(fg_color="#2C4212", text_color="#A3E635", text="✕ Done")
            self._batch_bar.pack(fill="x", padx=12, pady=(0, 4), before=self._btn_prev_page.master)
        else:
            self._btn_select_mode.configure(fg_color=BG_ELEVATED, text_color="#F5F5F7", text="Select")
            self._batch_bar.pack_forget()
        self._update_batch_label()
        self._render_clips_grid()

    def _update_batch_label(self) -> None:
        self._batch_lbl.configure(text=f"{len(self._selected_paths)} selected")

    def _toggle_card_select(self, clip: ClipInfo) -> None:
        key = str(clip.path)
        shift = False
        try:
            shift = bool(ctypes.windll.user32.GetAsyncKeyState(0x10) & 0x8000)
        except Exception:
            pass
        last = getattr(self, "_last_selected_path", "")
        if shift and last and last != key:
            order = [str(c.path) for c in self._get_filtered_clips()]
            if last in order and key in order:
                i, j = sorted((order.index(last), order.index(key)))
                self._selected_paths.update(order[i : j + 1])
        elif key in self._selected_paths:
            self._selected_paths.remove(key)
        else:
            self._selected_paths.add(key)
        self._last_selected_path = key
        self._update_batch_label()
        for item in self._rendered_cards:
            sel = item["path"] in self._selected_paths
            item["card"].configure(
                border_color=self._theme["accent"] if sel else BORDER_SUBTLE, border_width=2 if sel else 1
            )

    def _select_all_visible(self) -> None:
        for item in self._rendered_cards:
            self._selected_paths.add(item["path"])
            item["card"].configure(border_color=self._theme["accent"], border_width=2)
        self._update_batch_label()

    def _batch_delete_selected(self) -> None:
        if not self._selected_paths:
            return
        targets = [c for c in self._clips if str(c.path) in self._selected_paths]
        self._modal_open = True
        total = sum(getattr(c, "size_bytes", 0) or 0 for c in targets)
        ok = ask_confirm(
            self.root, f"Delete {len(targets)} clips?",
            "The selected clips will be moved to the Recycle Bin.",
            detail=f"Frees about {total / 1024 ** 3:.2f} GB — you can restore them from the Recycle Bin.",
        )
        self._modal_open = False
        if not ok:
            return
        deleted = 0
        for c in targets:
            if self._safe_delete_file(c.path):
                deleted += 1
        self._selected_paths.clear()
        self._toggle_select_mode()
        self.refresh_clips(force=True)
        self.toast.show("Batch Delete ✓", f"Removed {deleted} clip(s)")

    def _batch_upload_selected(self) -> None:
        targets = [c for c in self._clips if str(c.path) in self._selected_paths]
        if not targets:
            return
        if self.cfg.gdrive_local_sync_dir and Path(self.cfg.gdrive_local_sync_dir).is_dir():
            def worker() -> None:
                done_cnt = 0
                deleted_any = False
                for idx, c in enumerate(targets):
                    ok, _ = sync_clip_to_local_drive(
                        c.path, c.game, self.cfg.gdrive_local_sync_dir, self.cfg.gdrive_folder_name
                    )
                    if ok:
                        done_cnt += 1
                        if self._maybe_delete_after_drive(c.path):
                            deleted_any = True
                    self.toast.set_progress((idx + 1) / len(targets), f"Synced {done_cnt}/{len(targets)} clips...")
                def fin_loc() -> None:
                    self.toast.show(
                        "Drive Batch ✓",
                        f"Synced {done_cnt} clips" + (" & freed PC space" if deleted_any else " to Drive"),
                    )
                    if deleted_any:
                        self.refresh_clips(force=True)
                self._post_ui(fin_loc)
            self.toast.show("Drive Batch", f"Syncing {len(targets)} clips...", progress=0.05)
            threading.Thread(target=worker, daemon=True).start()
        elif self.gdrive.is_connected():
            def worker_api() -> None:
                done_cnt = 0
                deleted_any = False
                for idx, c in enumerate(targets):
                    ok, _ = self.gdrive.upload_clip(c.path, c.game, root_folder_name=self.cfg.gdrive_folder_name)
                    if ok:
                        done_cnt += 1
                        if self._maybe_delete_after_drive(c.path):
                            deleted_any = True
                    self.toast.set_progress((idx + 1) / len(targets), f"Uploaded {done_cnt}/{len(targets)}...")
                def fin_api() -> None:
                    self.toast.show(
                        "Drive Batch ✓",
                        f"Uploaded {done_cnt} clips" + (" & freed PC space" if deleted_any else ""),
                    )
                    if deleted_any:
                        self.refresh_clips(force=True)
                self._post_ui(fin_api)
            self.toast.show("Drive Batch", f"Uploading {len(targets)} clips...", progress=0.05)
            threading.Thread(target=worker_api, daemon=True).start()
        else:
            self._open_drawer("share")

    def _batch_merge_selected(self) -> None:
        targets = [c for c in self._clips if str(c.path) in self._selected_paths]
        if len(targets) < 2:
            self.toast.show("Batch Merge", "Select at least 2 clips to merge")
            return
        targets.sort(key=lambda c: c.created_at)
        out = targets[0].path.with_name(f"SMC_Montage_{int(time.time())}.mp4")
        self.toast.show("Merging Montage...", f"Joining {len(targets)} clips to MP4...", progress=0.25)

        def worker() -> None:
            ok, msg = merge_multiple_clips([c.path for c in targets], out)
            def done() -> None:
                if ok and out.is_file():
                    st = out.stat()
                    new_clip = probe_and_thumbnail(
                        ClipInfo(path=out, name=out.stem, game=targets[0].game, size_bytes=st.st_size, created_at=st.st_mtime)
                    )
                    save_meta_cache()
                    self._prepend_single_clip(new_clip)
                    self.toast.show(
                        "Montage Ready ✓", out.name, action_text="Open Clip →",
                        on_action=lambda c=new_clip: self._open_clip_from_toast(c), progress=1.0,
                    )
                else:
                    self.toast.show("Merge Error", msg[:60])
            self._post_ui(done)

        threading.Thread(target=worker, daemon=True).start()

    def _get_filtered_clips(self) -> list[ClipInfo]:
        query = self._search_var.get().strip().lower()
        game_f = self._game_filter_var.get()
        sort_mode = self._sort_var.get()
        coll = self._collection_mode
        now_ts = time.time()

        filtered = []
        seen_paths: set[str] = set()
        for c in self._clips:
            low_name = c.name.lower()
            if low_name.endswith(("_tmp_trim", "_tri")):
                continue  # temp output of an unfinished edit: never a second clip
            pkey = str(c.path).lower()
            if pkey in seen_paths:
                continue
            seen_paths.add(pkey)
            if not matches_game(game_f, c.game):
                continue
            if query and query not in c.name.lower() and query not in c.game.lower():
                continue
            if coll == "Session" and (now_ts - c.created_at) > 43200:
                continue
            elif coll == "Today" and (now_ts - c.created_at) > 86400:
                continue
            elif coll == "Week" and (now_ts - c.created_at) > 7 * 86400:
                continue
            elif coll == "★ Marked" and not getattr(c, "markers", None):
                continue
            elif coll == "★ Favorites" and not self._is_favorite(c):
                continue
            elif coll == "Edited" and not any(
                t in low_name for t in ("_trim", "_mix", "_cut_", "_merged", "montage")
            ):
                continue
            filtered.append(c)

        if sort_mode == "Largest":
            filtered.sort(key=lambda c: c.size_bytes, reverse=True)
        elif sort_mode == "Longest":
            filtered.sort(key=lambda c: c.duration_sec, reverse=True)
        else:
            filtered.sort(key=lambda c: c.created_at, reverse=True)
        return filtered

    def _install_smooth_scroll(
        self, scroll_frame: ctk.CTkScrollableFrame, pixels_per_notch: int = 120
    ):
        """Attach iOS-like physics momentum scrolling with smooth friction deceleration."""
        canvas = scroll_frame._parent_canvas
        canvas.configure(yscrollincrement=1)
        state = {"vel": 0.0, "job": None}

        def tick() -> None:
            state["job"] = None
            v = state["vel"]
            if abs(v) < 0.75:
                state["vel"] = 0.0
                return
            step = int(round(v))
            if step == 0:
                step = 1 if v > 0 else -1
            top, bot = canvas.yview()
            if (step < 0 and top <= 0.0) or (step > 0 and bot >= 1.0):
                # Elastic quick damp at scroll boundaries
                state["vel"] = 0.0
                return
            canvas.yview_scroll(step, "units")
            state["vel"] = v * 0.90
            state["job"] = scroll_frame.after(24, tick)

        def on_wheel(event) -> str:
            if getattr(event, "delta", 0):
                notches = -float(event.delta) / 120.0
                impulse = notches * (pixels_per_notch * 0.16)
                # Boost momentum smoothly on consecutive flicks
                state["vel"] = max(-110.0, min(110.0, state["vel"] * 0.7 + impulse))
                if state["job"] is None:
                    tick()
            return "break"

        self._bind_tree_event(scroll_frame, "<MouseWheel>", on_wheel)
        canvas.bind("<MouseWheel>", on_wheel)
        return on_wheel

    def _bind_tree_event(self, widget, sequence: str, callback) -> None:
        """Recursively bind an event to a widget and all its descendants."""
        try:
            widget.bind(sequence, callback)
        except Exception:
            pass
        for child in widget.winfo_children():
            self._bind_tree_event(child, sequence, callback)

    def _show_gallery_bg_menu(self, event) -> None:
        menu = tk.Menu(
            self.root,
            tearoff=0,
            bg=theme_engine.tc("#242424"),
            fg=theme_engine.tc("#F0F0F0"),
            activebackground=theme_engine.tc("#76B900"),
            activeforeground=theme_engine.tc("#0E1703"),
            bd=0,
            relief="flat",
            font=("Segoe UI", 10),
        )
        menu.add_command(label="↻   Refresh Clips", command=lambda: self.refresh_clips(force=True))
        menu.add_command(label="📂  Open Clips Folder", command=self._open_clips_folder)
        menu.add_separator()
        menu.add_command(label="⚡  Open Setup Wizard", command=self.open_setup_wizard)
        self._popup_context_menu(menu, event)

    def _show_clip_context_menu(self, event, clip: ClipInfo) -> None:
        menu = tk.Menu(
            self.root,
            tearoff=0,
            bg=theme_engine.tc("#242424"),
            fg=theme_engine.tc("#F0F0F0"),
            activebackground=theme_engine.tc("#76B900"),
            activeforeground=theme_engine.tc("#0E1703"),
            bd=0,
            relief="flat",
            font=("Segoe UI", 10),
        )
        menu.add_command(label="▶   Watch & Trim", command=lambda c=clip: self._open_inline_player(c))
        menu.add_command(label="↗   Open in MPC-HC", command=lambda p=clip.path: self._play_in_mpc(p))
        menu.add_command(
            label="☆   Remove from Favorites" if self._is_favorite(clip) else "★   Add to Favorites",
            command=lambda c=clip: self._toggle_favorite(c),
        )
        menu.add_separator()
        menu.add_command(label="📋  Copy as MP4", command=lambda c=clip: self._quick_copy_mp4(c))
        menu.add_command(label="💬  Compress for Discord (<10MB) + Copy", command=lambda c=clip: self._quick_discord_compress(c))
        menu.add_command(label="📂  Show in Explorer", command=lambda p=clip.path: self._show_in_explorer(p))
        menu.add_command(label="☁   Upload to Google Drive", command=lambda c=clip: self._quick_upload_drive(c))
        menu.add_command(label="✏   Rename Clip...", command=lambda c=clip: self._rename_clip(c))
        menu.add_separator()
        menu.add_command(
            label="🗑   Delete Clip",
            foreground="#F87171",
            activebackground="#B91C1C",
            activeforeground="#FFFFFF",
            command=lambda c=clip: self._delete_clip(c),
        )
        self._popup_context_menu(menu, event)

    def _popup_context_menu(self, menu: tk.Menu, event) -> None:
        if self._active_ctx_menu is not None:
            try:
                self._active_ctx_menu.unpost()
            except Exception:
                pass
        self._active_ctx_menu = menu
        self._modal_open = True

        def on_close(_e=None) -> None:
            self.root.after(120, lambda: setattr(self, "_modal_open", False))

        menu.bind("<Unmap>", on_close)
        try:
            menu.tk_popup(event.x_root, event.y_root)
        finally:
            try:
                menu.grab_release()
            except Exception:
                pass
            self.root.after(150, lambda: setattr(self, "_modal_open", False))

    def _show_in_explorer(self, path: Path) -> None:
        if path.exists():
            subprocess.Popen(["explorer", "/select,", str(path)])
        else:
            self._open_clips_folder()

    def _rename_clip(self, clip: ClipInfo) -> None:
        self._modal_open = True
        new_stem = simpledialog.askstring(
            "Rename Clip",
            "Enter new clip name:",
            initialvalue=clip.path.stem,
            parent=self.root,
        )
        self._modal_open = False
        if not new_stem:
            return
        safe_stem = "".join(ch if ch not in '<>:"/\\|?*' else "_" for ch in new_stem.strip())
        if not safe_stem or safe_stem == clip.path.stem:
            return
        target = clip.path.with_stem(safe_stem)
        if target.exists():
            self.toast.show("Rename Error", "A clip with that name already exists")
            return
        if "player" in self._drawer_frames:
            self._drawer_frames["player"].release_clip_handle(clip.path)
            gc.collect()
        try:
            clip.path.rename(target)
        except Exception as exc:
            self.toast.show("Rename Error", str(exc)[:60])
            return
        rename_clip_markers(clip.path, target)
        self.toast.show("Renamed ✓", target.name)
        self.refresh_clips(force=True)

    def _quick_discord_compress(self, clip: ClipInfo) -> None:
        MP4_EXPORT_DIR.mkdir(parents=True, exist_ok=True)
        out = MP4_EXPORT_DIR / f"{clip.path.stem}_discord_10mb.mp4"
        self.toast.show("Discord Compress", f"Encoding {clip.name} (<10MB)...", progress=0.3)

        def worker() -> None:
            ok, msg = compress_for_discord(clip.path, out, clip.duration_sec or 20.0, target_mb=9.2)
            def done() -> None:
                if ok and out.is_file():
                    copy_file_to_clipboard(out)
                    self.toast.show(
                        "Discord MP4 Copied ✓",
                        f"Press Ctrl+V to send ({format_size(out.stat().st_size)})",
                        progress=1.0,
                    )
                else:
                    self.toast.show("Discord Error", msg[:60])
            self._post_ui(done)

        threading.Thread(target=worker, daemon=True).start()

    # -- gallery card helpers -------------------------------------------------------------
    @staticmethod
    def _clip_badge(clip: ClipInfo) -> str:
        low = clip.name.lower()
        if "_mix" in low:
            return "MIX"
        if "_merged" in low or "montage" in low:
            return "MERGED"
        if "_cut_" in low or "_trim" in low:
            return "CUT"
        return ""

    def _attach_tooltip(self, widget, text: str) -> None:
        """Small tooltip for clipped text. It is destroyed on leave, click and when SMC hides."""
        state: dict = {"job": None, "win": None}

        def hide(_e=None) -> None:
            if state["job"] is not None:
                try:
                    widget.after_cancel(state["job"])
                except Exception:
                    pass
                state["job"] = None
            win = state["win"]
            state["win"] = None
            if win is not None:
                self._live_tooltips.discard(win)
                try:
                    win.destroy()
                except Exception:
                    pass

        def show() -> None:
            state["job"] = None
            if not self._overlay_visible:
                return
            try:
                x = widget.winfo_pointerx() + 12
                y = widget.winfo_pointery() + 16
                win = tk.Toplevel(self.root)
                win.overrideredirect(True)
                win.attributes("-topmost", True)
                win.configure(bg="#3A3A44", padx=1, pady=1)
                tk.Label(
                    win, text=text, bg="#17171B", fg="#F5F5F7", font=("Segoe UI", 9), padx=8, pady=4,
                    justify="left", wraplength=420,
                ).pack()
                win.geometry(f"+{x}+{y}")
                state["win"] = win
                self._live_tooltips.add(win)
            except Exception:
                state["win"] = None

        def enter(_e=None) -> None:
            hide()
            state["job"] = widget.after(450, show)

        widget.bind("<Enter>", enter, add="+")
        widget.bind("<Leave>", hide, add="+")
        widget.bind("<ButtonPress-1>", hide, add="+")
        widget.bind("<Destroy>", hide, add="+")

    @staticmethod
    def _ellipsize(text: str, limit: int) -> str:
        return text if len(text) <= limit else text[: max(1, limit - 1)].rstrip() + "…"

    def _forget_missing_clip(self, clip: ClipInfo) -> None:
        self._clips = [c for c in self._clips if str(c.path) != str(clip.path)]
        self._gallery_dirty = True
        self._update_carousel()
        self._render_clips_grid()

    def _start_hover_scrub(self, clip: ClipInfo, thumb_btn, state: dict) -> None:
        """Extract (once, cached on disk) a few frames so moving over the thumbnail scrubs it."""
        key = str(clip.path)
        if key in self._scrub_cimg_cache or state.get("loading"):
            return
        state["loading"] = True

        def worker() -> None:
            try:
                paths = extract_hover_scrub_frames(clip.path, count=8)
            except Exception:
                paths = []

            def done() -> None:
                state["loading"] = False
                imgs: list[ctk.CTkImage] = []
                for fp in paths:
                    try:
                        pil = Image.open(fp)
                        imgs.append(ctk.CTkImage(light_image=pil, dark_image=pil, size=(272, 153)))
                    except Exception:
                        continue
                if len(self._scrub_cimg_cache) >= 40:
                    self._scrub_cimg_cache.clear()
                self._scrub_cimg_cache[key] = imgs

            self._post_ui(done)

        threading.Thread(target=worker, daemon=True, name="CardScrub").start()

    def _build_single_card(self, clip: ClipInfo, row: int, col: int) -> dict:
        is_sel = str(clip.path) in self._selected_paths
        missing = not clip.path.exists()
        card = ctk.CTkFrame(
            self._clips_scroll,
            fg_color=BG_SURFACE,
            border_width=2 if is_sel else 1,
            border_color=self._theme["accent"] if is_sel else ("#7F1D1D" if missing else BORDER_SUBTLE),
            corner_radius=10,
        )
        card.grid(row=row, column=col, padx=6, pady=6, sticky="nsew")

        def on_card_click(_e=None, c=clip) -> None:
            if missing:
                return
            if self._select_mode:
                self._toggle_card_select(c)
            else:
                self._open_inline_player(c)

        cimg = None
        has_thumb = False
        thumb_btn = None
        if not missing and clip.thumb_path and clip.thumb_path.is_file():
            try:
                t_key = (str(clip.thumb_path), float(clip.thumb_path.stat().st_mtime))
                cimg = self._thumb_cache.get(t_key)
                if cimg is None:
                    pil_img = Image.open(clip.thumb_path)
                    cimg = ctk.CTkImage(light_image=pil_img, dark_image=pil_img, size=(272, 153))
                    if len(self._thumb_cache) >= 120:
                        self._thumb_cache.clear()
                    self._thumb_cache[t_key] = cimg
                has_thumb = True
            except Exception:
                cimg = None
        if cimg is not None:
            thumb_btn = ctk.CTkButton(
                card, image=cimg, text="", fg_color="#111113", hover_color="#111113",
                corner_radius=8, command=on_card_click, height=153,
            )
        else:
            thumb_btn = ctk.CTkButton(
                card, text="⚠  File missing" if missing else "🎬", height=153,
                fg_color="#241517" if missing else "#111113", hover_color="#111113",
                text_color="#FCA5A5" if missing else "#8E92A0",
                font=("Segoe UI", 13 if missing else 32), corner_radius=8, command=on_card_click,
            )
        thumb_btn.pack(fill="x", padx=6, pady=(6, 4))


        # --- always-visible badges on the thumbnail
        fav = self._is_favorite(clip)
        ctk.CTkButton(
            thumb_btn, text="★" if fav else "☆", width=26, height=24, corner_radius=6,
            fg_color="#141416", hover_color="#2A2A32",
            text_color="#FBBF24" if fav else "#9CA3AF", font=("Segoe UI", 13, "bold"),
            command=lambda c=clip: self._toggle_favorite(c),
        ).place(relx=0.96, rely=0.06, anchor="ne")

        if getattr(clip, "markers", None):
            ctk.CTkLabel(
                thumb_btn, text=f"★ {len(clip.markers)}", fg_color="#2E240B", text_color="#FBBF24",
                corner_radius=6, font=("Segoe UI", 10, "bold"), padx=6, pady=1,
            ).place(relx=0.04, rely=0.06, anchor="nw")

        if clip.duration_sec > 0:
            dur_badge = ctk.CTkLabel(
                thumb_btn, text=format_duration(clip.duration_sec), fg_color="#0B0B0D",
                text_color="#FFFFFF", corner_radius=5, font=("Segoe UI", 10, "bold"), padx=6, pady=1,
            )
            dur_badge.__dict__["_smc_skip"] = True  # ink on top of a thumbnail stays black in every theme
            dur_badge.place(relx=0.97, rely=0.95, anchor="se")
        badge = self._clip_badge(clip)
        if badge:
            ctk.CTkLabel(
                thumb_btn, text=badge, fg_color="#1E3A5F", text_color="#BAE6FD", corner_radius=5,
                font=("Segoe UI", 9, "bold"), padx=6, pady=1,
            ).place(relx=0.03, rely=0.95, anchor="sw")
        # --- text: game, then one muted line (full text in a tooltip)
        info = ctk.CTkFrame(card, fg_color="transparent")
        info.pack(fill="x", padx=10, pady=(2, 8))
        head = ctk.CTkFrame(info, fg_color="transparent")
        head.pack(fill="x")
        title_lbl = ctk.CTkLabel(
            head, text=self._ellipsize(clip.game, 24), font=("Segoe UI", 13, "bold"),
            text_color="#F5F5F7", anchor="w",
        )
        title_lbl.pack(side="left")
        meta_lbl = ctk.CTkLabel(
            head, text=format_size(clip.size_bytes), font=("Segoe UI", 10), text_color="#A1A1AA"
        )
        meta_lbl.pack(side="right")
        dt_str = datetime.fromtimestamp(clip.created_at).strftime("%b %d · %I:%M %p")
        sub_text = f"{dt_str}  ·  {clip.name}"
        sub_lbl = ctk.CTkLabel(
            info, text=self._ellipsize(sub_text, 40), font=("Segoe UI", 10),
            text_color="#8E92A0", anchor="w",
        )
        sub_lbl.pack(fill="x")
        full_text = f"{clip.game}\n{clip.name}\n{datetime.fromtimestamp(clip.created_at):%Y-%m-%d %H:%M:%S}"
        self._attach_tooltip(sub_lbl, full_text)
        self._attach_tooltip(title_lbl, full_text)

        # --- action row: always visible, plain words, nothing hidden behind hover
        acts = ctk.CTkFrame(card, fg_color="transparent")
        acts.pack(fill="x", padx=10, pady=(0, 10))

        def act_btn(text, width, cmd, fg, hover, color, expand=False):
            b = ctk.CTkButton(
                acts, text=text, width=width, height=30, corner_radius=8, fg_color=fg,
                hover_color=hover, text_color=color, font=("Segoe UI", 11, "bold"), command=cmd,
            )
            b.pack(side="left", padx=(0, 6), fill="x" if expand else None, expand=expand)
            return b

        if missing:
            act_btn("Remove from list", 130, lambda c=clip: self._forget_missing_clip(c),
                    "#7F1D1D", "#B91C1C", "#FFFFFF", expand=True)
        else:
            _pal = self._theme
            act_btn("Select" if self._select_mode else "Open", 70, on_card_click,
                    _pal["accent_soft"], _pal["accent"], _pal["accent"], expand=True)
            act_btn("Copy", 58, lambda c=clip: self._quick_copy_mp4(c),
                    _pal["bg_elevated"], _pal["bg_hover"], _pal["text_primary"])
            act_btn("Delete", 58, lambda c=clip: self._delete_clip(c),
                    _pal["bg_elevated"], mix(_pal["bg_elevated"], "#EF4444", 0.35), "#F87171")
        if self._gallery_wheel_handler:
            self._bind_tree_event(acts, "<MouseWheel>", self._gallery_wheel_handler)

        # the whole card opens the editor, not only one button
        for w in (card, info, head, title_lbl, meta_lbl, sub_lbl):
            w.bind("<ButtonRelease-1>", on_card_click, add="+")

        hover_state: dict = {"loading": False, "on": False, "job": None}

        def _pointer_inside() -> bool:
            try:
                px, py = card.winfo_pointerxy()
                return (
                    card.winfo_rootx() <= px < card.winfo_rootx() + card.winfo_width()
                    and card.winfo_rooty() <= py < card.winfo_rooty() + card.winfo_height()
                )
            except Exception:
                return False

        def _card_enter(_e=None) -> None:
            hover_state["on"] = True
            if not (self._select_mode and str(clip.path) in self._selected_paths):
                card.configure(border_color="#5B5B68", fg_color="#24242A")
            if not missing:
                self._start_hover_scrub(clip, thumb_btn, hover_state)

        def _card_leave(_e=None) -> None:
            if _pointer_inside():
                return
            hover_state["on"] = False
            if not (self._select_mode and str(clip.path) in self._selected_paths):
                card.configure(
                    border_color="#7F1D1D" if missing else BORDER_SUBTLE, fg_color=BG_SURFACE
                )
            if cimg is not None:
                try:
                    thumb_btn.configure(image=cimg)
                except Exception:
                    pass

        def _card_motion(e) -> None:
            frames = self._scrub_cimg_cache.get(str(clip.path))
            if not frames or not hover_state["on"]:
                return
            w = max(1, thumb_btn.winfo_width())
            idx = min(len(frames) - 1, max(0, int(e.x / w * len(frames))))
            try:
                thumb_btn.configure(image=frames[idx])
            except Exception:
                pass

        card.bind("<Enter>", _card_enter, add="+")
        card.bind("<Leave>", _card_leave, add="+")
        thumb_btn.bind("<Enter>", _card_enter, add="+")
        thumb_btn.bind("<Leave>", _card_leave, add="+")
        thumb_btn.bind("<Motion>", _card_motion, add="+")

        self._bind_tree_event(card, "<Button-3>", lambda e, c=clip: self._show_clip_context_menu(e, c))
        if self._gallery_wheel_handler:
            self._bind_tree_event(card, "<MouseWheel>", self._gallery_wheel_handler)

        return {
            "path": str(clip.path),
            "card": card,
            "thumb_btn": thumb_btn,
            "meta_lbl": meta_lbl,
            "cimg": cimg,
            "has_thumb": has_thumb,
        }

    def _prewarm_gallery(self) -> None:
        """Pre-render gallery cards off-screen after startup so opening Gallery feels 0ms instant."""
        if self._stopping or self._drawer_open or not self._gallery_dirty:
            return
        try:
            self._render_clips_grid()
            if self._mounted_drawer_key is None:
                self._drawer_frames["gallery"].place(relx=0, rely=0, relwidth=1, relheight=1)
                self._mounted_drawer_key = "gallery"
            self.root.update_idletasks()
        except Exception:
            pass

    def _gallery_render_sig(self) -> tuple:
        try:
            filtered = self._get_filtered_clips()
            pg = self._effective_page_size(len(filtered))
            items = filtered[self._current_page * pg : self._current_page * pg + pg]
            return (
                tuple((str(c.path), c.name, c.size_bytes, round(c.duration_sec or 0), bool(c.thumb_path),
                       self._is_favorite(c), len(getattr(c, "markers", None) or ())) for c in items),
                self._current_page, pg, self._gallery_cols, self._select_mode, len(filtered),
                self._theme.get("accent"), self._theme.get("bg_base"),
                hash(frozenset(self._selected_paths)), str(self._collection_mode),
            )
        except Exception:
            return (time.time(),)

    def _compute_gallery_slots(self, filtered, page_items, cols: int) -> list:
        slots: list[tuple[str, object, int, int]] = []
        if self._sort_var.get() == "Newest":
            now_dt = datetime.now()
            month_counts: dict[str, int] = {}
            for it in filtered:
                mk = datetime.fromtimestamp(it.created_at).strftime("%Y-%m")
                month_counts[mk] = month_counts.get(mk, 0) + 1
            cur_mk = ""
            cur_row = -1
            cur_col = 0
            for it in page_items:
                dt = datetime.fromtimestamp(it.created_at)
                mk = dt.strftime("%Y-%m")
                if mk != cur_mk:
                    cur_row += 1
                    tag = " \u2022 This Month" if (dt.year == now_dt.year and dt.month == now_dt.month) else ""
                    slots.append(("hdr", f"{dt.strftime('%B %Y')}{tag}  ({month_counts[mk]})", cur_row, 0))
                    cur_mk = mk
                    cur_row += 1
                    cur_col = 0
                slots.append(("card", it, cur_row, cur_col))
                cur_col += 1
                if cur_col >= cols:
                    cur_col = 0
                    cur_row += 1
        else:
            for idx, it in enumerate(page_items):
                r, col = divmod(idx, cols)
                slots.append(("card", it, r, col))
        return slots

    def _make_gallery_header(self, text: str, r: int, cols: int) -> None:
        pal = self._theme
        hdr = ctk.CTkFrame(self._clips_scroll, fg_color="transparent")
        hdr.grid(row=r, column=0, columnspan=cols, sticky="ew", padx=8, pady=(12 if r > 0 else 4, 4))
        ctk.CTkFrame(hdr, width=4, height=18, fg_color=pal["accent"], corner_radius=2).pack(side="left", padx=(0, 8))
        ctk.CTkLabel(hdr, text=text, font=("Segoe UI", 13, "bold"), text_color=pal["text_primary"]).pack(side="left")
        ctk.CTkFrame(hdr, height=1, fg_color=pal["border"]).pack(side="left", fill="x", expand=True, padx=(12, 4))

    def _reflow_gallery_in_place(self, filtered, page_items, cols: int) -> None:
        """Move existing cards to their new cells (no rebuild, no blank frames); only new ones are built."""
        keep = {id(it["card"]) for it in self._rendered_cards}
        for ch in self._clips_scroll.winfo_children():
            if id(ch) not in keep:
                ch.destroy()  # month headers (cheap to recreate)
        by_path = {it["path"]: it for it in self._rendered_cards}
        slots = self._compute_gallery_slots(filtered, page_items, cols)
        new_list: list[dict] = []
        for kind, payload, r, col in slots:
            if kind == "hdr":
                self._make_gallery_header(str(payload), r, cols)
            else:
                ex = by_path.get(str(payload.path))  # type: ignore[attr-defined]
                if ex is not None:
                    ex["card"].grid_configure(row=r, column=col)
                    new_list.append(ex)
                else:
                    new_list.append(self._build_single_card(payload, r, col))  # type: ignore[arg-type]
        self._rendered_cards = new_list
        self._last_render_sig = self._gallery_render_sig()

    def _render_clips_grid(self) -> None:
        sig_before = self._gallery_render_sig()
        if self._rendered_cards and sig_before == getattr(self, "_last_render_sig", None):
            self._gallery_dirty = False  # identical cards already on screen: no rebuild, no flicker
            return
        self._last_render_sig = None
        self._gallery_dirty = False
        covered = False
        if self._drawer_open and self._active_drawer == "gallery" and self._curtain_job is None:
            try:
                self._transition_curtain.place(relx=0, rely=0, relwidth=1, relheight=1)
                self._transition_curtain.tkraise()
                covered = True
                # failsafe: whatever happens below, the curtain never stays up
                self.root.after(900, lambda: self._transition_curtain.place_forget())
            except Exception:
                covered = False
        if self._batch_render_job:
            try:
                self.root.after_cancel(self._batch_render_job)
            except Exception:
                pass
            self._batch_render_job = None

        try:
            _y0 = float(self._clips_scroll._parent_canvas.yview()[0])
        except Exception:
            _y0 = 0.0
        _ctx = (self._current_page, self._game_filter_var.get(), self._sort_var.get())
        _keep_scroll = _y0 if (_ctx == getattr(self, "_scroll_ctx", None) and self._rendered_cards) else 0.0
        self._scroll_ctx = _ctx
        for child in self._clips_scroll.winfo_children():
            child.destroy()
        self._rendered_cards.clear()
        if _keep_scroll > 0.001:
            def _restore_scroll(y=_keep_scroll) -> None:
                try:
                    self._clips_scroll._parent_canvas.yview_moveto(y)
                except Exception:
                    pass
            self.root.after(30, _restore_scroll)
            self.root.after(120, _restore_scroll)

        # Adaptive columns (#10) — also works accurately during off-screen idle pre-warm
        target_w = self._current_width() if self._drawer_open else self._expanded_w
        dw = max(600, target_w - self.SIDEBAR_W)
        cols = max(3, min(5, dw // 295))
        if cols != self._gallery_cols:
            for c in range(max(cols, self._gallery_cols)):
                self._clips_scroll.grid_columnconfigure(c, weight=1 if c < cols else 0, uniform="col" if c < cols else "")
            self._gallery_cols = cols

        filtered = self._get_filtered_clips()
        total = len(filtered)
        pg_size = self._effective_page_size(total)
        total_pages = max(1, (total + pg_size - 1) // pg_size)
        self._current_page = min(self._current_page, total_pages - 1)
        start_i = self._current_page * pg_size
        page_items = filtered[start_i : start_i + pg_size]

        self._clips_count_lbl.configure(text=self._gallery_count_text(total))
        self._page_lbl.configure(text=f"Page {self._current_page + 1} / {total_pages}")
        self._btn_prev_page.configure(state="normal" if self._current_page > 0 else "disabled")
        self._btn_next_page.configure(
            state="normal" if self._current_page < total_pages - 1 else "disabled"
        )

        if not page_items:
            ctk.CTkLabel(
                self._clips_scroll,
                text="No clips found matching filter.",
                font=("Segoe UI", 13),
                text_color=self._theme["text_secondary"],
            ).grid(row=0, column=0, columnspan=cols, pady=60)
            if covered:  # the curtain must never stay up on an empty list (blank-screen bug)
                try:
                    self._transition_curtain.place_forget()
                except Exception:
                    pass
                self._curtain_job = None
            self._last_render_sig = self._gallery_render_sig()
            return

        slots = self._compute_gallery_slots(filtered, page_items, cols)

        def _render_slot(slot: tuple[str, object, int, int]) -> None:
            kind, payload, r, col = slot
            if kind == "hdr":
                self._make_gallery_header(str(payload), r, cols)
            else:
                self._rendered_cards.append(self._build_single_card(payload, r, col))  # type: ignore[arg-type]

        if covered:
            def _uncover() -> None:
                self._curtain_job = None
                self._transition_curtain.place_forget()

            self.root.update_idletasks()
            self._curtain_job = self.root.after(45, _uncover)

        # Micro-batch rendering keeps UI responsive even on large pages
        first_batch = min(len(slots), 24)
        for idx in range(first_batch):
            _render_slot(slots[idx])

        if len(slots) > first_batch:
            def _append_batch(pos: int = first_batch) -> None:
                self._batch_render_job = None
                end_i = min(len(slots), pos + 10)
                for idx in range(pos, end_i):
                    _render_slot(slots[idx])
                if end_i < len(slots):
                    self._batch_render_job = self.root.after(12, lambda n=end_i: _append_batch(n))

            self._batch_render_job = self.root.after(12, _append_batch)
        self._last_render_sig = self._gallery_render_sig()

    def _safe_delete_file(self, path: Path) -> bool:
        """Release any open player/mixer handle and delete path cleanly without WinError 32."""
        if "player" in self._drawer_frames:
            try:
                self._drawer_frames["player"].release_clip_handle(path)
            except Exception:
                pass
        gc.collect()
        for _ in range(8):
            try:
                if path.exists() and send_to_recycle_bin(path):
                    return True
                path.unlink(missing_ok=True)
                return not path.exists()
            except PermissionError:
                time.sleep(0.08)
            except OSError:
                time.sleep(0.08)
        return False

    def _delete_clip(self, clip: ClipInfo) -> None:
        """Delete a single clip and reflow remaining cards smoothly in-place without flashing."""
        self._modal_open = True
        confirm = ask_confirm(
            self.root, "Delete this clip?", clip.name,
            detail="It goes to the Recycle Bin, so you can still restore it.",
        )
        self._modal_open = False
        if not confirm:
            return

        if not self._safe_delete_file(clip.path):
            try:
                clip.path.unlink(missing_ok=True)
            except Exception as exc:
                self._modal_open = True
                show_error(self.root, "Couldn't delete", str(exc))
                self._modal_open = False
                return

        target_str = str(clip.path)
        self._clips = [c for c in self._clips if str(c.path) != target_str]
        self._last_clips_sig = tuple((str(c.path), c.created_at) for c in self._clips)
        self._update_carousel()

        # Remove ONLY the deleted card widget and smoothly re-grid existing cards!
        new_rendered: list[dict] = []
        for item in self._rendered_cards:
            if item["path"] == target_str:
                item["card"].destroy()
            else:
                new_rendered.append(item)
        self._rendered_cards = new_rendered

        filtered = self._get_filtered_clips()
        total = len(filtered)
        pg_size = self._effective_page_size(total)
        total_pages = max(1, (total + pg_size - 1) // pg_size)
        if self._current_page >= total_pages:
            self._current_page = max(0, total_pages - 1)
            self._render_clips_grid()
            return

        self._clips_count_lbl.configure(text=self._gallery_count_text(total))
        self._page_lbl.configure(text=f"Page {self._current_page + 1} / {total_pages}")
        self._btn_prev_page.configure(state="normal" if self._current_page > 0 else "disabled")
        self._btn_next_page.configure(
            state="normal" if self._current_page < total_pages - 1 else "disabled"
        )

        start_i = self._current_page * pg_size
        page_items = filtered[start_i : start_i + pg_size]
        if not page_items:
            self._render_clips_grid()
            return
        self._reflow_gallery_in_place(filtered, page_items, max(3, self._gallery_cols))

    def _quick_copy_mp4(self, clip: ClipInfo) -> None:
        self.toast.show("Preparing MP4", f"Converting {clip.name} to MP4...")

        def worker() -> None:
            ok, res = convert_to_mp4(clip.path)
            if ok and isinstance(res, Path):
                copied = copy_file_to_clipboard(res)
                self._post_ui(
                    lambda: self.toast.show(
                        "Copied MP4 ✓",
                        f"Press Ctrl+V anywhere to send {res.name}" if copied else "Clipboard copy failed",
                    )
                )
            else:
                self._post_ui(lambda: self.toast.show("MP4 Error", str(res)[:60]))

        threading.Thread(target=worker, daemon=True).start()

    def _maybe_delete_after_drive(self, path: Path) -> bool:
        if not getattr(self.cfg, "gdrive_delete_after_upload", False):
            return False
        if path.is_file():
            return self._safe_delete_file(path)
        return False

    def _quick_upload_drive(self, clip: ClipInfo) -> None:
        if self.gdrive.is_connected():
            self.toast.show("Google Drive", f"Uploading {clip.name} to {clip.game}/...")

            def worker() -> None:
                ok, res = self.gdrive.upload_clip(
                    clip.path, clip.game, root_folder_name=self.cfg.gdrive_folder_name, make_shareable=True
                )
                deleted = self._maybe_delete_after_drive(clip.path) if ok else False

                def done() -> None:
                    if ok:
                        self.root.clipboard_clear()
                        self.root.clipboard_append(res)
                        self.toast.show(
                            "Google Drive",
                            f"Uploaded {clip.name}" + (" & deleted from PC ✓" if deleted else " (link copied!)"),
                        )
                        if deleted:
                            self.refresh_clips(force=True)
                    else:
                        self.toast.show("Google Drive Error", res[:60])

                self._post_ui(done)

            threading.Thread(target=worker, daemon=True).start()
        elif self.cfg.gdrive_local_sync_dir and Path(self.cfg.gdrive_local_sync_dir).is_dir():
            self.toast.show("Google Drive", f"Syncing {clip.name} to Drive folder...")

            def local_worker() -> None:
                ok, res = sync_clip_to_local_drive(
                    clip.path, clip.game, self.cfg.gdrive_local_sync_dir, self.cfg.gdrive_folder_name
                )
                deleted = self._maybe_delete_after_drive(clip.path) if ok else False

                def done_loc() -> None:
                    self.toast.show(
                        "Drive Synced ✓" if ok else "Drive Sync Error",
                        ("Uploaded & freed PC space ✓" if deleted else res) if ok else res[:60],
                    )
                    if deleted:
                        self.refresh_clips(force=True)

                self._post_ui(done_loc)

            threading.Thread(target=local_worker, daemon=True).start()
        else:
            self.toast.show("Google Drive", "Sign in to Google Drive in 'Google Drive Sync' first")
            self._open_drawer("share")

    def _on_clip_trimmed_updated(self, final_clip: ClipInfo | None) -> None:
        if final_clip is not None:
            self._prepend_single_clip(final_clip)
        else:
            self.refresh_clips(force=True)

    def _open_inline_player(self, clip: ClipInfo) -> None:
        self._open_drawer("player")
        self._drawer_frames["player"].load_clip(clip, auto_play=True)

    def _open_latest_in_mpc(self) -> None:
        if self._clips:
            self._play_in_mpc(self._clips[0].path)
        else:
            self.toast.show("No Clips", f"No clips found in {self.cfg.clips_dir}")

    def _play_in_mpc(self, path: Path) -> None:
        if "player" in self._drawer_frames:
            self._drawer_frames["player"].stop_playback()
        ok = launch_in_mpc(path, self.cfg.mpc_path, self.cfg.mpc_fullscreen)
        if not ok:
            self._modal_open = True
            messagebox.showerror("Error", f"MPC-HC not found at:\n{self.cfg.mpc_path}")
            self._modal_open = False
        else:
            self.hide_overlay()

    def _open_clips_folder(self) -> None:
        p = Path(self.cfg.clips_dir)
        if p.exists():
            os.startfile(str(p))

    # ------------------------------------------------------------------ Apple Screen Time & Storage Drawer (#12, #22)
    def _build_stats_drawer(self, parent: ctk.CTkFrame) -> ctk.CTkFrame:
        from ui.stats_page import build_stats_page

        return build_stats_page(self, parent)

    def _refresh_stats_drawer(self) -> None:
        from ui.stats_page import refresh_stats_page

        refresh_stats_page(self)

    def _open_gallery_for_game(self, game: str) -> None:
        try:
            values = list(self._game_menu.cget("values"))
            self._game_filter_var.set(game if game in values else "All Games")
            self._current_page = 0
            self._gallery_dirty = True
        except Exception:
            pass
        self._open_drawer("gallery")

    # ------------------------------------------------------------------ Settings Drawer & Setup Wizard
    APP_VERSION_TEXT = f"v{APP_VERSION}"

    def _build_settings_drawer(self, parent: ctk.CTkFrame) -> ctk.CTkFrame:
        from ui.settings_page import build_settings_page

        return build_settings_page(self, parent)

    def _startup_enabled(self) -> bool:
        return bool(is_windows_startup_enabled())

    def _hotkey_in_use(self, hk: str, skip: tuple[str, int] = ("", -1)) -> str:
        """Name of what already uses this key combination ('' when free)."""
        hk = (hk or "").strip().lower()
        if not hk:
            return ""
        named = [
            ("overlay", 0, "opening SMC", self.cfg.hotkey_overlay),
            ("record", 0, "recording", getattr(self.cfg, "hotkey_record", "")),
            ("reptog", 0, "replay on/off", getattr(self.cfg, "hotkey_replay_toggle", "")),
            ("marker", 0, "highlight marker", getattr(self.cfg, "hotkey_marker", "")),
            ("ptt", 0, "push-to-talk", getattr(self.cfg, "hotkey_mic_ptt", "")),
            ("micmode", 0, "the mic mode switch", getattr(self.cfg, "hotkey_mic_mode", "")),
        ]
        for i, slot in enumerate(self._replay_slots()):
            named.append(("slot", i, f"replay button {i + 1}", slot.get("hotkey", "")))
        for kind, idx, label, val in named:
            if (kind, idx) == skip:
                continue
            if (val or "").strip().lower() == hk:
                return label
        return ""

    def _apply_clips_folder(self) -> None:
        new_dir = self._ent_clips.get().strip()
        if not new_dir:
            return
        try:
            Path(new_dir).mkdir(parents=True, exist_ok=True)
        except Exception as exc:
            self.toast.show("Folder error", str(exc)[:70])
            return
        changed = os.path.normcase(new_dir) != os.path.normcase(self.cfg.clips_dir)
        self.cfg.clips_dir = new_dir
        save_config(self.cfg)
        self.watcher._snapshot_existing_files()
        self.refresh_clips(force=True)
        if changed:
            self.toast.show("Clips folder changed", "Restarting the capture engine to use it…", duration_ms=2500)
            self.obs.restart_obs()
        else:
            self.toast.show("Clips folder", "Already using this folder", duration_ms=1500)

    def _autosave_general(self) -> None:
        """Save every simple on/off setting the moment it changes."""
        try:
            self.cfg.auto_sort_by_game = bool(self._var_autosort.get())
            self.cfg.toast_notifications = bool(self._var_toast.get())
            self.cfg.ui_sounds = bool(self._var_ui_sounds.get())
            self.cfg.track_pc_time = bool(self._var_track.get())
            self.cfg.clips_import_mode = "manual_only" if self._var_manual_lib.get() else "auto_folder"
            want_startup = bool(self._var_startup.get())
            if want_startup != bool(self.cfg.run_on_startup):
                self.cfg.run_on_startup = want_startup
                ok_st, st_msg = set_windows_startup(want_startup)
                if not ok_st:
                    self.toast.show("Startup", st_msg[:70])
            save_config(self.cfg)
            self.tracker.enabled = self.cfg.track_pc_time
            try:
                self._import_prompt_card.pack_forget()
            except Exception:
                pass
            self.refresh_clips(force=True)
        except Exception:
            pass

    def _quality_sub_text(self) -> str:
        """Short quality line for the sidebar (cached so the status refresh stays cheap)."""
        now = time.monotonic()
        cached = getattr(self, "_q_sub_cache", None)
        if cached and now - cached[0] < 20.0:
            return cached[1]
        from core.obs_config import QUALITY_PRESETS, active_preset_key, read_obs_settings_summary

        try:
            sm = read_obs_settings_summary(mode=self.cfg.obs_mode)
            key = active_preset_key(sm)
            name = QUALITY_PRESETS[key].label if key else "Custom"
            txt = f"{name} · {sm['height']}p · {sm['fps']} fps"
        except Exception:
            txt = "Quality, audio & sources"
        self._q_sub_cache = (now, txt)
        return txt

    def _refresh_quality_summary(self) -> None:
        self._q_sub_cache = None
        from core.obs_config import QUALITY_PRESETS, active_preset_key, estimate_mb_per_minute, read_obs_settings_summary

        try:
            sm = read_obs_settings_summary(mode=self.cfg.obs_mode)
            key = active_preset_key(sm)
            name = QUALITY_PRESETS[key].label if key else "Custom"
            txt = (
                f"{name}  ·  {sm['width']}x{sm['height']} at {sm['fps']} fps  ·  "
                f"about {estimate_mb_per_minute(sm):.0f} MB per minute"
            )
            self._quality_summary_lbl.configure(text=txt)
        except Exception:
            pass

    def open_setup_wizard(self) -> None:
        self._modal_open = True
        wiz = SetupWizardDialog(self.root, self.cfg, on_done=self._on_wizard_done, hotkeys=self.hotkeys)
        wiz.bind("<Destroy>", lambda e: setattr(self, "_modal_open", False) if e.widget is wiz else None)

    def _on_wizard_done(self) -> None:
        self._modal_open = False
        try:
            self._register_hotkeys()
        except Exception:
            pass
        try:
            if getattr(self.cfg, "theme_id", "") and self.cfg.theme_id != self._theme.get("id"):
                self._apply_theme(self.cfg.theme_id)
        except Exception:
            pass
        try:
            self._refresh_replay_row()
        except Exception:
            pass
        try:
            self._ent_clips.delete(0, "end")
            self._ent_clips.insert(0, self.cfg.clips_dir)
            self._var_autosort.set(bool(self.cfg.auto_sort_by_game))
            self._var_ui_sounds.set(bool(self.cfg.ui_sounds))
            self._var_follow_mouse.set(bool(self.cfg.follow_mouse_monitor))
            self._var_manual_lib.set(getattr(self.cfg, "clips_import_mode", "") == "manual_only")
            self._var_startup.set(bool(self.cfg.run_on_startup))
            self._var_explorer_ctx.set(is_explorer_open_with_registered())
            mode_map = {"screen": "Full Screen", "game": "Game Only", "auto": "Smart Auto"}
            self._cap_mode_choice = mode_map.get(getattr(self.cfg, "capture_mode", "auto"), "Smart Auto")
            self._cap_mode_bar.select(self._cap_mode_choice)
        except Exception:
            pass
        if getattr(self.cfg, "clips_import_mode", ""):
            try:
                self._import_prompt_card.pack_forget()
            except Exception:
                pass
        self.obs.set_follow_mouse_monitor(self.cfg.follow_mouse_monitor)
        self.obs.set_capture_source_mode(getattr(self.cfg, "capture_mode", "screen"))
        self.watcher._snapshot_existing_files()
        self.obs.restart_obs()
        self.refresh_clips(force=True)
        self.toast.show("Preferences Applied ✓", "SMC capture engine is ready!")

    def _add_setting_row(
        self,
        parent: ctk.CTkFrame,
        label: str,
        initial: str,
        browse_dir: bool = False,
        browse_file: bool = False,
    ) -> ctk.CTkEntry:
        row = ctk.CTkFrame(parent, fg_color="transparent")
        row.pack(fill="x", padx=14, pady=5)

        ctk.CTkLabel(row, text=label, width=185, anchor="w", font=("Segoe UI", 12)).pack(
            side="left", padx=(0, 8)
        )
        entry = ctk.CTkEntry(row, height=30, fg_color="#171717", border_color="#353535")
        entry.insert(0, initial)
        entry.pack(side="left", fill="x", expand=True, padx=4)

        if browse_dir or browse_file:
            def pick() -> None:
                self._modal_open = True
                chosen = (
                    filedialog.askdirectory(initialdir=entry.get())
                    if browse_dir
                    else filedialog.askopenfilename()
                )
                self._modal_open = False
                if chosen:
                    entry.delete(0, "end")
                    entry.insert(0, chosen)

            ctk.CTkButton(
                row, text="Browse", width=72, height=30, fg_color="#2E2E2E", command=pick
            ).pack(side="right")

        return entry

    def _add_hotkey_row(self, parent: ctk.CTkFrame, label: str, initial: str) -> HotkeyRecorder:
        row = ctk.CTkFrame(parent, fg_color="transparent")
        row.pack(fill="x", padx=14, pady=5)
        ctk.CTkLabel(row, text=label, width=185, anchor="w", font=("Segoe UI", 12)).pack(
            side="left", padx=(0, 8)
        )
        rec = HotkeyRecorder(
            row,
            initial=initial or "",
            width=260,
            height=30,
            on_change=lambda _hk: self._auto_save_hotkeys_from_ui(),
            on_listen_start=self.hotkeys.pause,
            on_listen_end=self.hotkeys.resume,
        )
        rec.pack(side="left", fill="x", expand=True, padx=4)
        return rec

    def _auto_save_hotkeys_from_ui(self) -> None:
        try:
            pairs = [
                ("overlay", self._ent_hk_overlay, "hotkey_overlay"),
                ("record", self._ent_hk_record, "hotkey_record"),
                ("reptog", self._ent_hk_reptog, "hotkey_replay_toggle"),
                ("marker", self._ent_hk_marker, "hotkey_marker"),
            ]
            for kind, widget, attr in pairs:
                val = widget.get().strip().lower()
                if kind == "overlay" and not val:
                    val = "alt+z"
                clash = self._hotkey_in_use(val, skip=(kind, 0)) if val else ""
                if clash:
                    self.toast.show("Key already used", f"{val.upper()} is already used for {clash}")
                    widget.set(getattr(self.cfg, attr, ""))
                    continue
                setattr(self.cfg, attr, val)
            save_config(self.cfg)
            self._register_hotkeys()
            self.toast.show("Shortcuts saved", "Active everywhere in Windows", duration_ms=1500)
        except Exception:
            pass

    def _apply_theme(self, theme_id: str, save: bool = True) -> None:
        """User-driven switch: a quick fade-dip hides the repaint so it feels like one smooth change."""
        if not save:
            self._apply_theme_now(theme_id, save)
            return
        if getattr(self, "_theme_fading", False):
            return
        self._theme_fading = True
        steps_out, steps_in = 5, 8

        def _alpha(v):
            try:
                self.root.attributes("-alpha", max(0.0, min(1.0, v)))
            except Exception:
                pass

        def _down(i=0):
            if i < steps_out:
                _alpha(1.0 - 0.30 * (i + 1) / steps_out)
                self.root.after(14, _down, i + 1)
            else:
                try:
                    self._apply_theme_now(theme_id, save)
                    self.root.update_idletasks()
                except Exception:
                    pass
                _up(0)

        def _up(i=0):
            if i < steps_in:
                _alpha(0.70 + 0.30 * (i + 1) / steps_in)
                self.root.after(16, _up, i + 1)
            else:
                _alpha(1.0)
                self._theme_fading = False

        _down()

    def _apply_theme_now(self, theme_id: str, save: bool = True) -> None:
        old_pal = getattr(self, "_theme", get_theme("nvidia_night"))
        pal = set_active_theme(theme_id)
        self._theme = pal
        if save:
            self.cfg.theme_id = pal["id"]
            save_config(self.cfg)
        try:
            ctk.set_appearance_mode(pal["mode"])
        except Exception:
            pass

        try:
            self.root.configure(fg_color=pal["bg_base"])
        except Exception:
            pass
        for btn in self._theme_cards.values():  # theme preview tiles keep their own colours
            btn.__dict__["_smc_skip"] = True
        try:
            theme_engine.retheme_tree(
                self.root, pal, old_pal, skip_children_of=[self._clips_scroll]
            )
        except Exception:
            pass
        # widgets that paint themselves on canvases
        for w in self._iter_widgets(self.root):
            if isinstance(w, (iOSSwitch, SegmentedPillBar, HotkeyRecorder)):
                try:
                    w.apply_palette(pal)
                except Exception:
                    pass
        for name in ("player",):
            fr = self._drawer_frames.get(name)
            if fr is not None and hasattr(fr, "apply_palette"):
                try:
                    fr.apply_palette(pal)
                except Exception:
                    pass
        try:
            self.toast.apply_palette(pal)
        except Exception:
            pass
        try:
            if self._sidebar_pill is not None:
                self._sidebar_pill.configure(fg_color=pal["accent"])
        except Exception:
            pass
        try:
            self._btn_update_badge.configure(
                fg_color=pal["accent"], hover_color=pal["accent_hover"], text_color=pal["accent_text"]
            )
        except Exception:
            pass
        for tid, btn in self._theme_cards.items():
            tpal = THEMES[tid]
            is_cur = tid == pal["id"]
            try:
                with theme_engine.suspend():
                    btn.configure(
                        fg_color=tpal["bg_surface"],
                        hover_color=tpal["bg_hover"],
                        text_color=tpal["accent"],
                        border_width=2 if is_cur else 1,
                        border_color=tpal["accent"] if is_cur else tpal["border"],
                    )
            except Exception:
                pass
        if save:
            self._gallery_dirty = True
            self._render_clips_grid()
            self.toast.show("Theme Applied ✓", f"{pal['name']} ({pal['mode'].title()})", duration_ms=2000)

    def _iter_widgets(self, root):
        stack = [root]
        while stack:
            w = stack.pop()
            yield w
            try:
                stack.extend(w.winfo_children())
            except Exception:
                pass

    def _toggle_explorer_menu(self) -> None:
        if self._var_explorer_ctx.get():
            ok, msg = register_explorer_open_with()
        else:
            ok, msg = unregister_explorer_open_with()
        self.toast.show("Windows Explorer Menu", msg if ok else f"Error: {msg}")

    def _set_as_default_video_app(self) -> None:
        from core.win_integration import register_default_app_capabilities

        register_explorer_open_with()
        register_default_app_capabilities()
        self._var_explorer_ctx.set(True)
        open_windows_default_apps_settings()
        self.toast.show("Default video player", "Choose SMC for .mp4 and .mkv in the Windows page that opened", duration_ms=4000)

    def _schedule_periodic_update_check(self) -> None:
        if self._stopping:
            return
        if self.cfg.update_manifest_url:
            threading.Thread(target=self._check_updates_bg, daemon=True).start()
        # Re-check automatically every 6 hours even if ClipVault stays running in background
        self.root.after(6 * 3600 * 1000, self._schedule_periodic_update_check)

    def _check_updates_bg(self) -> None:
        info = check_for_updates(getattr(self.cfg, "update_manifest_url", ""))
        if not info:
            return
        self._pending_update_info = info

        def show_upd() -> None:
            try:
                self._btn_update_badge.configure(text=f"✨ v{info['version']}")
                self._btn_update_badge.pack(side="right", padx=3)
            except Exception:
                pass
            if hasattr(self, "_upd_status_lbl"):
                self._upd_status_lbl.configure(
                    text=f"Update v{info['version']} available! Click Check for Updates to install.",
                    text_color="#76B900",
                )
            self.toast.show(
                f"Update Available (v{info['version']})",
                info.get("notes") or "Click Update Now to install without reinstalling.",
                duration_ms=8000,
                action_text="Update Now →",
                on_action=lambda inf=info: self._start_remote_update(inf),
            )

        self._post_ui(show_upd)

    def _check_updates_manual(self) -> None:
        url = self._ent_upd_url.get().strip() if hasattr(self, "_ent_upd_url") else ""
        if url:
            self.cfg.update_manifest_url = url
            save_config(self.cfg)
        if not url:
            self._upd_status_lbl.configure(text="Enter a version.json URL or use 'Install Update File (.zip/.exe)'.", text_color="#FBBF24")
            return
        self._upd_status_lbl.configure(text="Checking for updates...", text_color="#38BDF8")

        def worker() -> None:
            info = check_for_updates(url)
            def done() -> None:
                if info:
                    self._upd_status_lbl.configure(
                        text=f"New v{info['version']} ready! Installing...", text_color="#76B900"
                    )
                    self._start_remote_update(info)
                else:
                    self._upd_status_lbl.configure(
                        text=f"SMC v{APP_VERSION} is up to date ✓", text_color="#76B900"
                    )
            self._post_ui(done)

        threading.Thread(target=worker, daemon=True).start()

    def _start_remote_update(self, info: dict) -> None:
        pkg = info.get("zip_url") or info.get("installer_url") or ""
        if not pkg:
            return
        self._pending_update_info = None
        try:
            self._btn_update_badge.pack_forget()
        except Exception:
            pass
        self.toast.show(f"Updating to v{info['version']}", "Downloading update package...", progress=0.05)

        def worker() -> None:
            ok, msg = apply_update_package(
                pkg,
                on_progress=lambda p: self.toast.set_progress(p, f"Downloading v{info['version']} ({int(p*100)}%)..."),
            )
            def fin() -> None:
                if ok:
                    self.toast.show("Restarting for Update", msg, progress=1.0)
                    self.root.after(700, self.quit_app)
                else:
                    self.toast.show("Update Error", msg[:70])
            self._post_ui(fin)

        threading.Thread(target=worker, daemon=True).start()

    def _install_local_update_file(self) -> None:
        self._modal_open = True
        p = filedialog.askopenfilename(
            title="Select SMC Update Package",
            filetypes=[("Update Packages", "*.zip *.exe"), ("All Files", "*.*")],
        )
        self._modal_open = False
        if not p:
            return
        ok, msg = apply_update_package(p)
        if ok:
            self.toast.show("Updating SMC", msg)
            self.root.after(700, self.quit_app)
        else:
            self.toast.show("Update Error", msg[:70])

    # ------------------------------------------------------------------ OBS Status & Events
    def _handle_obs_action(self) -> None:
        st = self.obs.status
        if not st.obs_running:
            self.obs.launch_obs()
            self.toast.show("Capture Engine", "Starting built-in engine...")
        elif not st.connected:
            self.obs.restart_obs()
            self.toast.show("Capture Engine", "Restarting built-in capture engine...")
        else:
            self._open_drawer("obs_mixer")

    def _update_obs_ui(self, st: OBSStatus) -> None:
        self._obs_status = st
        self._refresh_status_bar()
        sig = (
            st.obs_running,
            st.connected,
            st.is_recording,
            st.record_timecode if st.is_recording else "",
            st.is_replay_active,
        )
        if sig == self._last_obs_sig:
            return
        self._last_obs_sig = sig

        if not st.obs_running:
            self._pulse_rec = False
            self._pulse_rep = False
            self._row_mix_sub.configure(text="Starting built-in OBS...", text_color="#808080")
            self._row_rec_sub.configure(text="Starting engine...", text_color="#909090")
            self._row_rec_btn.configure(text="▶", text_color="#909090")
            self._row_rep_sub.configure(text="", text_color="#909090")
            self._row_rep_btn.configure(text="Save", text_color="#707078")
            self._sync_live_pulse_loop()
            return

        if not st.connected:
            self._rnnoise_synced = False
            self._pulse_rec = False
            self._pulse_rep = False
            self._row_mix_sub.configure(text="Connecting built-in OBS...", text_color="#808080")
            self._row_rec_sub.configure(text="Connecting...", text_color="#909090")
            self._row_rec_btn.configure(text="●", text_color="#FBBF24")
            self._row_rep_sub.configure(text="", text_color="#909090")
            self._row_rep_btn.configure(text="Save", text_color="#808088")
            self._sync_live_pulse_loop()
            return

        if not getattr(self, "_rnnoise_synced", False):
            self._rnnoise_synced = True
            threading.Thread(
                target=lambda: self.obs.set_mic_noise_suppression(
                    bool(getattr(self.cfg, "mic_noise_suppression", True))
                ),
                daemon=True,
            ).start()

        self._row_mix_sub.configure(text=self._quality_sub_text(), text_color="#808080")

        self._pulse_rec = bool(st.is_recording)
        self._pulse_rep = False

        if st.is_recording:
            self._row_rec_sub.configure(text=f"● Recording {st.record_timecode}", text_color="#F43F5E")
            self._row_rec_btn.configure(text="Stop", text_color="#F43F5E")
        else:
            self._row_rec_sub.configure(text="Start / Stop recording", text_color="#909090")
            self._row_rec_btn.configure(text="Start", text_color=self._theme["accent"])

        self._refresh_replay_row()
        if st.is_replay_active:
            self._row_rep_btn.configure(text="Save", text_color="#E5E5EA")
        else:
            self._row_rep_btn.configure(text="Off", text_color="#707078")

        self._sync_live_pulse_loop()

    def _sync_live_pulse_loop(self) -> None:
        if (self._pulse_rec or self._pulse_rep) and not self._stopping:
            if self._rec_pulse_canvas is not None:
                if self._pulse_rec and not self._rec_pulse_canvas.winfo_ismapped():
                    self._rec_pulse_canvas.pack(side="right", padx=(0, 2))
                elif not self._pulse_rec and self._rec_pulse_canvas.winfo_ismapped():
                    self._rec_pulse_canvas.pack_forget()
            if self._pulse_job is None:
                self._tick_live_pulse()
        else:
            if self._pulse_job is not None:
                try:
                    self.root.after_cancel(self._pulse_job)
                except Exception:
                    pass
                self._pulse_job = None
            for cv in (self._rec_pulse_canvas, self._rep_pulse_canvas):
                if cv is not None:
                    cv.delete("all")
                    if cv.winfo_ismapped():
                        cv.pack_forget()

    def _tick_live_pulse(self) -> None:
        self._pulse_job = None
        if self._stopping or not (self._pulse_rec or self._pulse_rep):
            return
        import math
        self._pulse_phase += 1
        ph = self._pulse_phase * 0.45
        for active, cv, col in (
            (self._pulse_rec, self._rec_pulse_canvas, "#F43F5E"),
            (self._pulse_rep, self._rep_pulse_canvas, "#76B900"),
        ):
            if cv is None:
                continue
            cv.delete("all")
            if not active:
                continue
            for idx, x in enumerate((3, 8, 13)):
                h = 4 + 7 * (0.5 + 0.5 * math.sin(ph + idx * 1.4))
                y0, y1 = 8 - h / 2, 8 + h / 2
                cv.create_line(x, y0, x, y1, fill=col, width=2, capstyle=tk.ROUND)
        self._pulse_job = self.root.after(95, self._tick_live_pulse)

    def _on_obs_bridge_event(self, ev: dict) -> None:
        ev_type = ev.get("event", "")
        raw_path = ev.get("path", "")
        game_name = ev.get("game", "Desktop")

        if ev_type == "recording_started":
            self._rec_started_at = time.time()
            if self.cfg.toast_notifications:
                hk = (getattr(self.cfg, "hotkey_record", "") or "").upper().replace("+", " + ")
                sub = f"Press {hk} again to stop" if hk else "Recording in progress"
                self._post_ui(lambda s=sub: self.toast.show("Recording started", s, duration_ms=2600))
            return

        if ev_type == "folder_clip_removed":
            self._post_ui(lambda: self.refresh_clips(force=False))
            return

        if ev_type in ("replay_saved", "recording_stopped", "folder_clip_detected") and raw_path:
            if ev_type == "folder_clip_detected" and self.watcher.was_recently_handled(raw_path):
                return
            save_wall_ts = time.time()
            rec_start_ts = self._rec_started_at
            if ev_type == "recording_stopped":
                self._rec_started_at = None
            if ev_type != "folder_clip_detected":
                self.watcher.mark_handled(raw_path)
                self.tracker.record_clip_saved()

            event_slots = self._take_pending_slot() if ev_type == "replay_saved" else []

            def handle_saved() -> None:
                final_path = Path(raw_path)
                if ev_type != "folder_clip_detected" and self.cfg.auto_sort_by_game:
                    moved = wait_and_organize_clip(raw_path, self.cfg.clips_dir, game_name)
                    if moved:
                        final_path = moved
                else:
                    for _ in range(30):
                        if is_video_file_ready(final_path):
                            break
                        time.sleep(0.2)

                if not is_video_file_ready(final_path):
                    return
                if ev_type == "replay_saved":
                    if event_slots:
                        # shorter buttons first (cut from the untouched file), then the longest in place
                        self._derive_replay_clips(final_path, event_slots[1:])
                        final_path = self._trim_replay_to_last(final_path, event_slots[0])
                self.watcher.mark_handled(final_path)
                for _ in range(40):  # the freshly cut file can stay locked for a moment (antivirus / muxer)
                    if is_video_file_ready(final_path):
                        break
                    time.sleep(0.25)

                st = final_path.stat()
                try:
                    rel = final_path.relative_to(Path(self.cfg.clips_dir))
                    folder_game = rel.parts[0] if len(rel.parts) > 1 else game_name
                except Exception:
                    folder_game = game_name

                clean_g = clean_game_name(folder_game, final_path.name)
                if clean_g == "Desktop" and ev_type != "folder_clip_detected":
                    det_g, _ = detect_active_game()
                    if det_g != "Desktop":
                        clean_g = det_g

                if getattr(self.cfg, "clips_import_mode", "") == "manual_only" and ev_type != "folder_clip_detected":
                    sp = str(final_path.resolve())
                    if sp not in self.cfg.imported_clips:
                        self.cfg.imported_clips.append(sp)
                        save_config(self.cfg)

                new_clip = probe_and_thumbnail(
                    ClipInfo(
                        path=final_path,
                        name=final_path.stem,
                        game=clean_g,
                        size_bytes=st.st_size,
                        created_at=st.st_mtime,
                    )
                )
                if ev_type in ("replay_saved", "recording_stopped") and self._pending_markers:
                    dur = max(1.0, float(new_clip.duration_sec or 60.0))
                    start_ts = rec_start_ts if (ev_type == "recording_stopped" and rec_start_ts) else (save_wall_ts - dur)
                    matched = [
                        max(0.0, min(dur, m_ts - start_ts))
                        for m_ts in list(self._pending_markers)
                        if (start_ts - 1.5) <= m_ts <= (save_wall_ts + 1.5)
                    ]
                    if matched:
                        new_clip.markers = set_clip_markers(final_path, matched)
                save_meta_cache()

                if ev_type != "folder_clip_detected":
                    if self.cfg.ui_sounds:
                        self._post_ui(lambda: play_ui_sound("save", True))
                    if self.cfg.toast_notifications:
                        if ev_type == "recording_stopped":
                            self._post_ui(
                                lambda g=clean_g: self.toast.show(
                                    "Recording stopped \u2713", f"Saved: {g} \u2022 {final_path.name}", duration_ms=3600
                                )
                            )
                        else:
                            self._post_ui(
                                lambda g=clean_g: self.toast.show("Clip Saved", f"{g} • {final_path.name}", style="nvidia")
                            )

                self._post_ui(lambda rp=str(raw_path): self._prepend_single_clip(new_clip, replace_path=rp))

                if self.cfg.gdrive_auto_upload:
                    uploaded_ok = False
                    share_url = ""
                    if self.gdrive.is_connected():
                        ok_up, res_up = self.gdrive.upload_clip(
                            final_path,
                            clean_g,
                            root_folder_name=self.cfg.gdrive_folder_name,
                            make_shareable=True,
                        )
                        uploaded_ok = ok_up
                        if ok_up and str(res_up).startswith("http"):
                            share_url = str(res_up)
                    elif self.cfg.gdrive_local_sync_dir and Path(self.cfg.gdrive_local_sync_dir).is_dir():
                        ok_loc, _ = sync_clip_to_local_drive(
                            final_path, clean_g, self.cfg.gdrive_local_sync_dir, self.cfg.gdrive_folder_name
                        )
                        uploaded_ok = ok_loc

                    if uploaded_ok:
                        deleted = self._maybe_delete_after_drive(final_path)

                        def _on_drive_done(g=clean_g, d=deleted, url=share_url) -> None:
                            if url:
                                try:
                                    self.root.clipboard_clear()
                                    self.root.clipboard_append(url)
                                except Exception:
                                    pass
                            self.toast.show(
                                "Drive Link Copied ✓" if url else "Drive Synced",
                                f"{g}/{final_path.name}"
                                + (" • Link in clipboard" if url else "")
                                + (" (freed PC)" if d else ""),
                                action_text="Copy Link" if url else "",
                                on_action=(
                                    lambda u=url: (
                                        self.root.clipboard_clear(),
                                        self.root.clipboard_append(u),
                                    )
                                )
                                if url
                                else None,
                                style="nvidia",
                            )
                            if d:
                                self.refresh_clips(force=True)

                        self._post_ui(_on_drive_done)

            threading.Thread(target=handle_saved, daemon=True).start()

    def _prepend_single_clip(self, new_clip: ClipInfo, replace_path: str = "") -> None:
        drop = {str(new_clip.path)}
        if replace_path:
            drop.add(str(replace_path))
        self._clips = [c for c in self._clips if str(c.path) not in drop]
        self._clips.insert(0, new_clip)
        self._last_clips_sig = tuple((str(c.path), c.created_at) for c in self._clips)
        games = sorted({c.game for c in self._clips})
        self._game_menu.configure(values=["All Games"] + games)
        self._update_carousel()
        self._gallery_dirty = True
        if self._drawer_open and self._active_drawer == "gallery":
            self._render_clips_grid()

    def _schedule_stats_refresh(self) -> None:
        if self._overlay_visible:
            self._refresh_status_bar()
            summary = self.tracker.get_today_summary()
            self._row_stats_sub.configure(
                text=f"Today: {format_hm(summary['total_pc_seconds'])} on PC"
            )
            if self._drawer_open and self._active_drawer == "stats":
                self._refresh_stats_drawer()
        self.root.after(5000, self._schedule_stats_refresh)

    # ------------------------------------------------------------------ Keyboard, Click Outside & Hotkeys
    def _on_key_press(self, event) -> None:
        if (event.state & 0x0004) and event.keysym.lower() in ("k", "f"):
            self._open_spotlight()
            return

        # Don't intercept typing inside search or settings inputs
        w_class = event.widget.__class__.__name__.lower()
        if "entry" in w_class:
            if event.keysym == "Escape":
                self.hide_overlay()
            return

        if self._drawer_open and self._active_drawer == "player":
            if self._drawer_frames["player"].handle_key(event.keysym):
                return

        if event.keysym == "Escape":
            self.hide_overlay()

    def _start_click_outside_poll(self) -> None:
        if self._click_poll_id:
            try:
                self.root.after_cancel(self._click_poll_id)
            except Exception:
                pass
            self._click_poll_id = None
        if self._overlay_visible:
            self._click_poll_id = self.root.after(60, self._poll_click_outside)

    def _poll_click_outside(self) -> None:
        self._click_poll_id = None
        if not self._overlay_visible:
            return
        try:
            if not self._modal_open and not self._player_fullscreen and not self._pip_mode:
                user32 = ctypes.windll.user32
                l_down = bool(user32.GetAsyncKeyState(0x01) & 0x8000)
                r_down = bool(user32.GetAsyncKeyState(0x02) & 0x8000)
                any_down = l_down or r_down
                if any_down and not self._prev_mouse_down:
                    pt = ctypes.wintypes.POINT()
                    user32.GetCursorPos(ctypes.byref(pt))
                    win_rc = ctypes.wintypes.RECT()
                    hwnd = self._root_hwnd()
                    if hwnd and user32.GetWindowRect(hwnd, ctypes.byref(win_rc)):
                        outside = (
                            pt.x < win_rc.left
                            or pt.x > win_rc.right
                            or pt.y < win_rc.top
                            or pt.y > win_rc.bottom
                        )
                    else:
                        outside = pt.x > self._current_width() or pt.x < 0 or pt.y < 0 or pt.y > self._sh
                    if outside and self._point_in_child_window(pt.x, pt.y):
                        outside = False
                    if outside:
                        self.hide_overlay()
                        return
                self._prev_mouse_down = any_down
            else:
                self._prev_mouse_down = False
        except Exception:
            pass
        if self._overlay_visible:
            self._click_poll_id = self.root.after(60, self._poll_click_outside)

    def _point_in_child_window(self, x: int, y: int) -> bool:
        """True when (x, y) is inside the Audio card, the Studio window or a toast."""
        try:
            if self.toast.contains_point(x, y):
                return True
        except Exception:
            pass
        player = self._drawer_frames.get("player")
        if player is None:
            return False
        try:
            user32 = ctypes.windll.user32
            rc = ctypes.wintypes.RECT()
            for hwnd in player.floating_window_hwnds():
                if user32.GetWindowRect(hwnd, ctypes.byref(rc)) and rc.left <= x <= rc.right and rc.top <= y <= rc.bottom:
                    return True
        except Exception:
            pass
        return False

    def _hotkey_toggle_record(self) -> None:
        """Record shortcut: toggles OBS recording; the start / stop toasts come from the OBS bridge events."""
        if not self.obs.status.connected:
            self._post_ui(lambda: self.toast.show("Recorder not ready", "Give it a few seconds and try again", duration_ms=2200))
            return
        self.obs.toggle_record()

    def _register_hotkeys(self) -> None:
        items = []
        if self.cfg.hotkey_overlay:
            items.append((self.cfg.hotkey_overlay, lambda: self._post_ui(self.toggle_overlay)))
        for _i, _slot in enumerate(self._enabled_slots()):
            if _slot.get("hotkey"):
                items.append((_slot["hotkey"], lambda i=_i: self._save_replay_slot(i)))
        if getattr(self.cfg, "hotkey_mic_mode", ""):
            items.append((self.cfg.hotkey_mic_mode, lambda: self._post_ui(self._toggle_mic_mode)))
        if getattr(self.cfg, "hotkey_record", ""):
            items.append((self.cfg.hotkey_record, self._hotkey_toggle_record))
        if getattr(self.cfg, "hotkey_replay_toggle", ""):
            items.append((self.cfg.hotkey_replay_toggle, self.obs.toggle_replay_buffer))
        if getattr(self.cfg, "hotkey_marker", ""):
            items.append((self.cfg.hotkey_marker, lambda: self._post_ui(self._mark_highlight_moment)))
        self.hotkeys.set_hotkeys(items)
        # Sync hotkey widgets across Settings and Capture Panel
        for attr, val in (
            ("_ent_hk_overlay", self.cfg.hotkey_overlay),
            ("_ent_hk_replay", self.cfg.hotkey_replay),
            ("_ent_hk_record", getattr(self.cfg, "hotkey_record", "")),
            ("_ent_hk_reptog", getattr(self.cfg, "hotkey_replay_toggle", "")),
            ("_ent_hk_marker", getattr(self.cfg, "hotkey_marker", "")),
        ):
            w = getattr(self, attr, None)
            if w is not None and hasattr(w, "set_hotkey") and w.get() != (val or ""):
                try:
                    w.set_hotkey(val or "")
                except Exception:
                    pass
        obs_panel = self._drawer_frames.get("obs_mixer") if hasattr(self, "_drawer_frames") else None
        if obs_panel is not None:
            for attr, val in (
                ("_hk_overlay", self.cfg.hotkey_overlay),
                ("_hk_replay", self.cfg.hotkey_replay),
                ("_hk_record", getattr(self.cfg, "hotkey_record", "")),
                ("_hk_reptog", getattr(self.cfg, "hotkey_replay_toggle", "")),
                ("_hk_marker", getattr(self.cfg, "hotkey_marker", "")),
            ):
                w = getattr(obs_panel, attr, None)
                if w is not None and hasattr(w, "set_hotkey") and w.get() != (val or ""):
                    try:
                        w.set_hotkey(val or "")
                    except Exception:
                        pass

    def _mark_highlight_moment(self) -> None:
        now = time.time()
        self._pending_markers = [t for t in self._pending_markers if (now - t) <= 2700.0]
        self._pending_markers.append(now)
        if self.cfg.ui_sounds:
            play_ui_sound("save", True)
        self.toast.show(
            "★ Highlight Marked!",
            "Moment pinned — will appear on your clip timeline",
            style="nvidia",
        )

    def toggle_overlay(self) -> None:
        if self._overlay_visible:
            self.hide_overlay()
        else:
            self.show_overlay()

    def show_overlay(self) -> None:
        self._show_anim_token["cancelled"] = True
        old_job = self._show_anim_token.get("job")
        if old_job is not None:
            try:
                self.root.after_cancel(old_job)
            except Exception:
                pass
            self._show_anim_token["job"] = None
        self._overlay_visible = True
        self._prev_mouse_down = False
        self._update_work_area()
        w, h = self._current_width(), self._current_height()
        target_x = self._wa_left
        start_x = target_x - 48
        y = self._wa_top
        sx = max(0.25, float(getattr(self, "_dpi_sx", 1.0) or 1.0))
        sy = max(0.25, float(getattr(self, "_dpi_sy", 1.0) or 1.0))
        phys_y = int(round(y / sy))

        self.root.geometry(f"{w}x{h}+{start_x}+{y}")
        try:
            self.root.attributes("-alpha", 0.0)
        except Exception:
            pass
        self.root.deiconify()
        self.root.lift()
        self.root.focus_force()
        self.root.update_idletasks()

        hwnd = self._root_hwnd()
        u32 = ctypes.windll.user32
        swp_flags = 0x0001 | 0x0004 | 0x0010  # SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE

        def glide_step(p: float) -> None:
            cx = start_x + (target_x - start_x) * p
            if hwnd:
                u32.SetWindowPos(hwnd, None, int(round(cx / sx)), phys_y, 0, 0, swp_flags)
            try:
                self.root.attributes("-alpha", max(0.0, min(1.0, p)))
            except Exception:
                pass

        def _on_show_done() -> None:
            if self._overlay_visible and self._drawer_open and self._active_drawer == "player":
                self._drawer_frames["player"].resume_video_visibility()

        def _begin_glide() -> None:
            if not self._overlay_visible:
                return
            if self._drawer_open and self._active_drawer == "player":
                self._drawer_frames["player"].resume_video_visibility()
            animate_value(
                self.root,
                0.0,
                1.0,
                duration_ms=260,
                on_step=glide_step,
                on_done=_on_show_done,
                curve="ease_out",
                state_token=self._show_anim_token,
            )

        self._show_anim_token["job"] = self.root.after(12, _begin_glide)
        self._start_click_outside_poll()

    def _destroy_tooltips(self) -> None:
        for w in list(self._live_tooltips):
            try:
                w.destroy()
            except Exception:
                pass
        self._live_tooltips.clear()

    def hide_overlay(self, immediate: bool = False) -> None:
        self._destroy_tooltips()
        self._show_anim_token["cancelled"] = True
        old_job = self._show_anim_token.get("job")
        if old_job is not None:
            try:
                self.root.after_cancel(old_job)
            except Exception:
                pass
            self._show_anim_token["job"] = None
        if self._curtain_job is not None:
            try:
                self.root.after_cancel(self._curtain_job)
            except Exception:
                pass
            self._curtain_job = None
            self._transition_curtain.place_forget()
        if self._player_fullscreen:
            self._drawer_frames["player"].set_fullscreen(False)
        if "player" in self._drawer_frames:
            self._drawer_frames["player"].stop_playback(hide_video=True)
            self._drawer_frames["player"].close_floating_windows()
        self._overlay_visible = False
        if self._click_poll_id:
            try:
                self.root.after_cancel(self._click_poll_id)
            except Exception:
                pass
            self._click_poll_id = None

        if immediate or self._pip_mode:
            self.root.withdraw()
            return

        start_x = self._wa_left
        end_x = start_x - 36
        sx = max(0.25, float(getattr(self, "_dpi_sx", 1.0) or 1.0))
        sy = max(0.25, float(getattr(self, "_dpi_sy", 1.0) or 1.0))
        phys_y = int(round(self._wa_top / sy))
        hwnd = self._root_hwnd()
        u32 = ctypes.windll.user32
        swp_flags = 0x0001 | 0x0004 | 0x0010

        try:
            cur_alpha = float(self.root.attributes("-alpha"))
        except Exception:
            cur_alpha = 1.0

        def _dismiss_step(p: float) -> None:
            cx = start_x + (end_x - start_x) * p
            if hwnd:
                u32.SetWindowPos(hwnd, None, int(round(cx / sx)), phys_y, 0, 0, swp_flags)
            try:
                self.root.attributes("-alpha", max(0.0, cur_alpha * (1.0 - p)))
            except Exception:
                pass

        def _dismiss_done() -> None:
            if not self._overlay_visible and not self._stopping:
                self.root.withdraw()

        animate_value(
            self.root,
            0.0,
            1.0,
            duration_ms=145,
            on_step=_dismiss_step,
            on_done=_dismiss_done,
            curve="ease_out",
            state_token=self._show_anim_token,
        )

    def _start_tray(self) -> None:
        menu = pystray.Menu(
            pystray.MenuItem(
                f"Open Overlay ({self.cfg.hotkey_overlay.upper()})",
                lambda: self._post_ui(self.show_overlay),
                default=True,
            ),
            pystray.MenuItem("Preferences Wizard", lambda: self._post_ui(self._open_wizard_from_tray)),
            pystray.MenuItem("Save Replay", lambda: self._save_primary_replay()),
            pystray.MenuItem("Exit", lambda: self._post_ui(self.quit_app)),
        )
        self._tray_icon = pystray.Icon("SMC", _create_tray_icon_image(), "SMC", menu)
        threading.Thread(target=self._tray_icon.run, daemon=True, name="TrayIcon").start()

    def _open_wizard_from_tray(self) -> None:
        self.show_overlay()
        self.open_setup_wizard()

    def quit_app(self) -> None:
        self._stopping = True
        if self._open_ipc_sock is not None:
            try:
                self._open_ipc_sock.close()
            except Exception:
                pass
        self.hotkeys.stop()
        try:
            self._mic_gate.stop(restore=True)
        except Exception:
            pass
        if "player" in self._drawer_frames:
            self._drawer_frames["player"].shutdown()
        try:
            self.toast._destroy_now()
        except Exception:
            pass
        self.obs.stop()
        self.tracker.stop()
        self.watcher.stop()
        if self._tray_icon:
            try:
                self._tray_icon.stop()
            except Exception:
                pass
        self.root.destroy()

    def run(self) -> None:
        self.root.mainloop()
