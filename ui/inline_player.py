"""Non-blocking embedded MPC-HC player with thread-safe UI queue, multi-track audio mixer, Drive & Discord share."""

from __future__ import annotations

import ctypes
import ctypes.wintypes as wt
import queue
import subprocess
import threading
import time
import tkinter as tk
from pathlib import Path
from typing import Callable

import customtkinter as ctk

from PIL import Image

from config import AppConfig, save_config
from core.cloud_share import GoogleDriveClient, sync_clip_to_local_drive
from core.live_audio_mixer import LiveAudioMixer
from core.media_engine import (
    MP4_EXPORT_DIR,
    ClipInfo,
    add_clip_marker,
    capture_video_frame,
    compress_for_discord,
    convert_to_mp4,
    copy_file_to_clipboard,
    export_audio_mix,
    extract_audio_waveform,
    extract_hover_scrub_frames,
    format_duration,
    format_size,
    get_clip_markers,
    inspect_audio_tracks,
    launch_in_mpc,
    probe_and_thumbnail,
    save_meta_cache,
    set_clip_markers,
    trim_and_merge_segments,
    trim_clip,
)
from ui import theme_engine
from ui.apple_theme import apply_win11_glass, iOSSwitch
from ui.audio_studio import AudioStudioWindow
from ui.themes import get_theme
from ui.timeline_bar import TimelineBar

WM_COPYDATA = 0x004A
WM_COMMAND = 0x0111
GWL_STYLE = -16
WS_CHILD = 0x40000000
WS_CAPTION = 0x00C00000
WS_THICKFRAME = 0x00040000
WS_BORDER = 0x00800000

SMTO_ABORTIFHUNG = 0x0002
SMTO_BLOCK = 0x0001
SWP_NOZORDER = 0x0004
SWP_NOACTIVATE = 0x0010
SWP_FRAMECHANGED = 0x0020
SWP_NOCOPYBITS = 0x0400
SWP_ASYNCWINDOWPOS = 0x4000

# MPC-HC MpcApi.h constants
CMD_CONNECT = 0x50000000
CMD_PLAYMODE = 0x50000002
CMD_NOWPLAYING = 0x50000003
CMD_CURRENTPOSITION = 0x50000007

CMD_OPENFILE = 0xA0000000
CMD_PLAY = 0xA0000004
CMD_PAUSE = 0xA0000005
CMD_STOP = 0xA0000006
CMD_CLOSEFILE = 0xA0000007
CMD_SETPOSITION = 0xA0002000
CMD_GETCURRENTPOSITION = 0xA0003004

MPC_VIEW_PRESET_MINIMAL = 827
MPC_VIEW_VF_FROMINSIDE = 839
MPC_PLAY_PAUSE = 889
MPC_FRAME_STEP = 891
MPC_RATE_DEC = 894
MPC_RATE_INC = 895
MPC_RATE_RESET = 896


class _COPYDATASTRUCT(ctypes.Structure):
    _fields_ = [("dwData", ctypes.c_size_t), ("cbData", wt.DWORD), ("lpData", ctypes.c_void_p)]


_WNDPROC = ctypes.WINFUNCTYPE(ctypes.c_longlong, wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM)


class _WNDCLASSEXW(ctypes.Structure):
    _fields_ = [
        ("cbSize", wt.UINT),
        ("style", wt.UINT),
        ("lpfnWndProc", _WNDPROC),
        ("cbClsExtra", ctypes.c_int),
        ("cbWndExtra", ctypes.c_int),
        ("hInstance", wt.HINSTANCE),
        ("hIcon", wt.HANDLE),
        ("hCursor", wt.HANDLE),
        ("hbrBackground", wt.HANDLE),
        ("lpszMenuName", wt.LPCWSTR),
        ("lpszClassName", wt.LPCWSTR),
        ("hIconSm", wt.HANDLE),
    ]


_user32 = ctypes.windll.user32
_kernel32 = ctypes.windll.kernel32
_user32.DefWindowProcW.argtypes = [wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM]
_user32.DefWindowProcW.restype = ctypes.c_longlong
_user32.RegisterClassExW.argtypes = [ctypes.POINTER(_WNDCLASSEXW)]
_user32.CreateWindowExW.argtypes = [
    wt.DWORD, wt.LPCWSTR, wt.LPCWSTR, wt.DWORD,
    ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int,
    wt.HWND, wt.HMENU, wt.HINSTANCE, wt.LPVOID,
]
_user32.CreateWindowExW.restype = wt.HWND
_user32.SendMessageTimeoutW.argtypes = [
    wt.HWND, wt.UINT, wt.WPARAM, ctypes.c_void_p,
    wt.UINT, wt.UINT, ctypes.POINTER(ctypes.c_size_t),
]
_user32.SendMessageTimeoutW.restype = ctypes.c_ssize_t
_user32.PostMessageW.argtypes = [wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM]
_user32.SetWindowPos.argtypes = [
    wt.HWND, wt.HWND, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int, wt.UINT
]


def _suppress_lav_tray_icons() -> None:
    """Ensure LAV Splitter / Audio / Video decoders never spawn 3 extra icons in the Windows Tray."""
    try:
        import winreg

        for sub in ("Audio", "Splitter", "Video"):
            with winreg.CreateKey(winreg.HKEY_CURRENT_USER, f"Software\\LAV\\{sub}") as key:
                winreg.SetValueEx(key, "TrayIcon", 0, winreg.REG_DWORD, 0)
    except Exception:
        pass


def _set_pid_audio_volume(pid: int, volume_0_to_100: float, muted: bool) -> None:
    """Set exact Windows CoreAudio session volume & mute for MPC-HC's process."""
    if not pid:
        return
    try:
        import comtypes
        from pycaw.pycaw import AudioUtilities, ISimpleAudioVolume

        comtypes.CoInitialize()
        try:
            vol_scalar = max(0.0, min(1.0, float(volume_0_to_100) / 100.0))
            for session in AudioUtilities.GetAllSessions():
                if session.Process and session.Process.pid == pid:
                    ctl = session._ctl.QueryInterface(ISimpleAudioVolume)
                    ctl.SetMasterVolume(vol_scalar, None)
                    ctl.SetMute(1 if muted else 0, None)
                    break
        finally:
            comtypes.CoUninitialize()
    except Exception:
        pass


from .widgets_extra import attach_tip  # noqa: E402


class InlinePlayerPanel(ctk.CTkFrame):
    """Thread-safe embedded MPC-HC player with multi-track audio mixer, trim, Drive & Discord share."""

    def __init__(
        self,
        master: ctk.CTkBaseClass,
        cfg: AppConfig,
        gdrive: GoogleDriveClient,
        on_back: Callable[[], None],
        on_clip_updated: Callable[[ClipInfo | None], None],
        on_fullscreen_change: Callable[[bool], None] | None = None,
        on_notify: Callable | None = None,
        on_open_clip: Callable[[ClipInfo], None] | None = None,
        on_navigate_clip: Callable[[int], None] | None = None,
        on_pip_change: Callable[[bool], None] | None = None,
    ) -> None:
        pal = get_theme(getattr(cfg, "theme_id", "nvidia_night"))
        super().__init__(master, fg_color=pal["bg_base"], corner_radius=0)
        self._pal = pal
        self.cfg = cfg
        self.gdrive = gdrive
        self.on_back = on_back
        self.on_clip_updated = on_clip_updated
        self.on_fullscreen_change = on_fullscreen_change
        self.on_notify = on_notify
        self.on_open_clip = on_open_clip
        self.on_navigate_clip = on_navigate_clip
        self.on_pip_change = on_pip_change

        self._clip: ClipInfo | None = None
        self._mpc_proc: subprocess.Popen | None = None
        self._mpc_hwnd: int = 0
        self._ipc_hwnd: int = 0
        self._ipc_ready = threading.Event()
        self._ipc_thread: threading.Thread | None = None
        self._wndproc_cb = None

        # Thread-safe UI queue: NO background thread ever calls widget.after() directly!
        self._ui_queue: queue.SimpleQueue[Callable[[], None]] = queue.SimpleQueue()
        self._cmd_queue: queue.Queue[tuple] = queue.Queue()
        self._stop_worker = threading.Event()
        self._cmd_thread = threading.Thread(target=self._ipc_cmd_worker, daemon=True, name="MPC-Cmd")
        self._cmd_thread.start()

        self._duration = 1.0
        self._duration_locked = False
        self._current_sec = 0.0
        self._playing = False
        self._audio_enabled = True
        self._volume_pct = 85.0
        self._is_fullscreen = False
        self._is_pip = False
        self._tracks_visible = False
        self._cinema = False
        self._video_revealed = True
        self._reveal_job = None
        self._scrubbing = False
        self._scrub_job = None
        self._scrub_target = None
        self._scrub_sent = -1.0
        self._tracks_panel = None
        self._track_rows: list[dict] = []
        self._tracks_pinned = False
        self._tracks_popover: tk.Toplevel | None = None
        self._trim_expanded = False
        self._live_mix_mode = False
        self._tracks: list[dict] = []
        self._track_controls: list[dict] = []
        self._track_regions: dict[int, list[tuple[float, float, float]]] = {}
        self._audio_studio_win: AudioStudioWindow | None = None
        self._cut_segments: list[tuple[float, float]] = []
        self._open_start: float | None = None  # Start pressed, End not pressed yet
        self._sel_seg: int | None = None
        self._last_time_text = ""
        self._speed_steps = [0.5, 1.0, 1.5, 2.0]
        self._speed_idx = 1
        self._scrub_frames: list[Path] = []
        self._scrub_img_cache: dict[int, ctk.CTkImage] = {}
        self._scrub_win: tk.Toplevel | None = None
        self._scrub_lbl: ctk.CTkLabel | None = None
        self._scrub_ts_lbl: ctk.CTkLabel | None = None
        self._hud_hide_job: str | None = None
        self._fs_controls_hidden = False
        self._resize_debounce_id: str | None = None
        self._last_mpc_bounds: tuple[int, int, int, int] | None = None
        self._zoom = 1.0
        self._pan_rx = 0.5
        self._pan_ry = 0.5
        self._drag_origin: tuple[int, int, float, float] | None = None
        self._dragged = False
        self.live_mixer = LiveAudioMixer()

        self._build_ui()
        self._drain_ui_queue()

    def _post_ui(self, fn: Callable[[], None]) -> None:
        self._ui_queue.put(fn)

    def _drain_ui_queue(self) -> None:
        if self._stop_worker.is_set():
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
        self.after(25, self._drain_ui_queue)

    def _build_ui(self) -> None:
        pal = self._pal
        self._top_bar = ctk.CTkFrame(self, fg_color=pal["bg_surface"], height=48, corner_radius=0)
        self._top_bar.pack(fill="x")
        self._top_bar.pack_propagate(False)

        self._back_btn = ctk.CTkButton(
            self._top_bar,
            text="‹ Back",
            width=72,
            height=30,
            fg_color=pal["bg_elevated"],
            hover_color=pal["bg_hover"],
            text_color=pal["text_primary"],
            font=("Segoe UI", 12, "bold"),
            command=self._handle_back,
        )
        self._back_btn.pack(side="left", padx=(10, 4), pady=9)

        ctk.CTkButton(
            self._top_bar,
            text="‹",
            width=28,
            height=30,
            fg_color=pal["bg_elevated"],
            hover_color=pal["bg_hover"],
            text_color=pal["text_primary"],
            font=("Segoe UI", 15, "bold"),
            command=lambda: self._navigate_adjacent(-1),
        ).pack(side="left", padx=2, pady=9)

        ctk.CTkButton(
            self._top_bar,
            text="›",
            width=28,
            height=30,
            fg_color=pal["bg_elevated"],
            hover_color=pal["bg_hover"],
            text_color=pal["text_primary"],
            font=("Segoe UI", 15, "bold"),
            command=lambda: self._navigate_adjacent(1),
        ).pack(side="left", padx=(2, 6), pady=9)

        snap_b = ctk.CTkButton(
            self._top_bar,
            text="📸 Photo",
            width=72,
            height=30,
            fg_color=pal["bg_elevated"],
            hover_color=pal["bg_hover"],
            text_color=pal["text_primary"],
            font=("Segoe UI", 11, "bold"),
            command=self._snap_current_frame,
        )
        snap_b.pack(side="right", padx=(2, 10), pady=9)
        attach_tip(snap_b, "Save the current frame as a picture (also copied, ready to paste)")

        drive_b = ctk.CTkButton(
            self._top_bar,
            text="☁ Drive",
            width=66,
            height=30,
            fg_color=pal["bg_elevated"],
            hover_color=pal["bg_hover"],
            text_color=pal["text_primary"],
            font=("Segoe UI", 11, "bold"),
            command=self._upload_to_drive,
        )
        drive_b.pack(side="right", padx=2, pady=9)
        attach_tip(drive_b, "Upload this clip to your Google Drive")

        disc_b = ctk.CTkButton(
            self._top_bar,
            text="💬 Discord",
            width=84,
            height=30,
            fg_color="#313358",
            hover_color="#4752C4",
            text_color="#E0E4FF",
            font=("Segoe UI", 11, "bold"),
            command=self._export_discord_menu,
        )
        disc_b.pack(side="right", padx=2, pady=9)
        attach_tip(disc_b, "Shrink the clip under Discord's upload limit and copy it, ready to paste")

        copy_b = ctk.CTkButton(
            self._top_bar,
            text="📋 Copy",
            width=70,
            height=30,
            fg_color=pal["bg_elevated"],
            hover_color=pal["bg_hover"],
            text_color=pal["text_primary"],
            font=("Segoe UI", 11, "bold"),
            command=self._copy_clip_as_mp4,
        )
        copy_b.pack(side="right", padx=2, pady=9)
        attach_tip(copy_b, "Copy the video file — then paste it (Ctrl+V) in Discord, WhatsApp, etc.")

        self._title_lbl = ctk.CTkLabel(
            self._top_bar,
            text="",
            font=("Segoe UI", 12, "bold"),
            text_color=pal["text_primary"],
            anchor="w",
        )
        self._title_lbl.pack(side="left", fill="x", expand=True, padx=4)

        # The stage takes all spare space; the video box inside it is sized to the clip's real
        # aspect ratio, so the picture fills it (no huge black bars above and below).
        self._stage = ctk.CTkFrame(self, fg_color="transparent")
        self._video_box = ctk.CTkFrame(self._stage, fg_color="#050505", corner_radius=8)
        self._video_box.pack_propagate(False)
        self._video_box.grid_propagate(False)

        # Hidden dummy containers kept for backwards internal cleanup refs; real Audio UI uses floating Medal popover
        self._tracks_drawer = ctk.CTkFrame(self, fg_color=pal["bg_surface"], corner_radius=8, height=1)
        self._tracks_inner = ctk.CTkFrame(self._tracks_drawer, fg_color="transparent")

        # 1) Visual Filmstrip + Ruler + Multi-Track Waveform Timeline Bar (bottom-most dock)
        self._tl_box = ctk.CTkFrame(self, fg_color=pal["timeline_bg"], corner_radius=8)
        self._timeline = TimelineBar(
            self._tl_box,
            on_seek=self._on_timeline_seek,
            on_range_change=self._on_range_changed,
            on_hover_time=self._on_timeline_hover,
            on_hover_leave=self._hide_scrub_preview,
            on_segments_change=self._on_segments_dragged,
            on_segment_select=self._select_segment,
            on_scrub=self._on_timeline_scrub,
            on_scrub_end=self._on_timeline_scrub_end,
            height=96,
            bg=pal["timeline_bg"],
        )
        self._timeline.set_palette(pal)
        self._timeline.pack(fill="x", padx=6, pady=(6, 2))

        self._cuts_bar = ctk.CTkFrame(self._tl_box, fg_color="transparent", height=28)

        # 2) ONE toolbar: transport | cutting | save.  (The old second "trim drawer" row is gone;
        #    the hidden frame below only keeps legacy references alive.)
        self._trim_drawer = ctk.CTkFrame(self, fg_color=pal["bg_surface"], corner_radius=8)
        self._range_lbl = ctk.CTkLabel(self._trim_drawer, text="", font=("Segoe UI", 10), text_color=pal["accent"])

        self._ctrl_bar = ctk.CTkFrame(self, fg_color=pal["bg_surface"], corner_radius=8, height=46)
        self._ctrl_bar.pack_propagate(False)
        ctrl = self._ctrl_bar

        def tb_btn(parent, text, command, width, kind="neutral"):
            colors = {
                "neutral": (pal["bg_elevated"], pal["bg_hover"], pal["text_primary"]),
                "accent": (pal["accent"], pal["accent_hover"], pal["accent_text"]),
                "cut": (pal["accent_soft"], pal["accent"], pal["accent"]),
                "mark": ("#3A2F0D", "#5A4712", "#FBBF24"),
                "quiet": ("transparent", pal["bg_hover"], pal["text_secondary"]),
            }[kind]
            btn = ctk.CTkButton(
                parent, text=text, width=width, height=30, corner_radius=8,
                fg_color=colors[0], hover_color=colors[1], text_color=colors[2],
                font=("Segoe UI", 11, "bold"), command=command,
            )
            return btn

        def divider(parent):
            ctk.CTkFrame(parent, width=1, height=22, fg_color=pal["border"]).pack(side="left", padx=8)

        left_ctrl = ctk.CTkFrame(ctrl, fg_color="transparent")
        left_ctrl.pack(side="left", padx=(8, 0), pady=7)

        # (play / ±5s live in the video bar right under the picture; this stays as an unseen ref)
        self._play_btn = tb_btn(left_ctrl, "\u25b6", self._toggle_play, 44, "accent")
        self._cut_btn = tb_btn(left_ctrl, "\u2702  Start cut", self._cut_toggle, 112, "cut")
        self._cut_btn.pack(side="left", padx=2)
        attach_tip(self._cut_btn, "Click once where the part you want to keep begins, move on, click again where it ends  (keys: I / O)")
        _db = tb_btn(left_ctrl, "Delete", self._delete_segment, 58, "quiet")
        _db.pack(side="left", padx=2)
        attach_tip(_db, "Remove the selected cut")
        _cb = tb_btn(left_ctrl, "Clear", self._clear_cut_segments, 50, "quiet")
        _cb.pack(side="left", padx=2)
        attach_tip(_cb, "Remove all cuts")
        divider(left_ctrl)
        tb_btn(left_ctrl, "\u2605 Mark", self._add_current_marker, 76, "mark").pack(side="left", padx=2)

        right_ctrl = ctk.CTkFrame(ctrl, fg_color="transparent")
        right_ctrl.pack(side="right", padx=8, pady=7)

        self._trim_btn = tb_btn(right_ctrl, "Save cuts", self._do_trim, 96, "accent")
        self._trim_btn.pack(side="right", padx=(6, 0))
        self._tracks_btn = tb_btn(right_ctrl, "\U0001f50a Audio", self._toggle_tracks_drawer, 84)
        self._tracks_btn.pack(side="right", padx=(6, 0))
        attach_tip(self._tracks_btn, "Audio Studio: play each track alone, change volume, silence parts")
        self._wave_on = True
        self._wave_btn = tb_btn(right_ctrl, "〰 Wave", self._toggle_wave, 70, "quiet")
        self._wave_btn.pack(side="right", padx=(6, 0))
        attach_tip(self._wave_btn, "Show / hide the sound wave strip on the timeline")
        self._replace_var = ctk.BooleanVar(value=False)
        iOSSwitch(
            right_ctrl, text="Replace", variable=self._replace_var,
            width=34, height=20, active_color="#EF4444",
        ).pack(side="right", padx=(6, 2))

        self._status_lbl = ctk.CTkLabel(
            ctrl, text="", font=("Segoe UI", 11, "bold"), text_color=pal["accent"], anchor="w"
        )
        self._status_lbl.pack(side="left", fill="x", expand=True, padx=(10, 6))
        self._trim_toggle_btn = ctk.CTkButton(self._trim_drawer, text="", width=1)  # legacy ref, never shown

        # 4) Sleek Video Transport Bar directly under Video Viewport (like Medal Screenshot #1)
        self._vid_bar = ctk.CTkFrame(self, fg_color=pal["bg_sidebar"], corner_radius=6, height=44)
        self._vid_bar.pack_propagate(False)

        self._vid_prog_cv = tk.Canvas(
            self._vid_bar, height=6, bg=pal["bg_base"], highlightthickness=0, bd=0, cursor="hand2"
        )
        self._vid_prog_cv.pack(fill="x", padx=8, pady=(4, 2))
        self._vid_prog_cv.bind("<Button-1>", self._on_vid_prog_click)
        self._vid_prog_cv.bind("<B1-Motion>", self._on_vid_prog_click)

        vid_row = ctk.CTkFrame(self._vid_bar, fg_color="transparent")
        vid_row.pack(fill="both", expand=True, padx=8, pady=(0, 3))

        self._vid_play_btn = ctk.CTkButton(
            vid_row,
            text="▶",
            width=30,
            height=24,
            fg_color="transparent",
            hover_color=pal["bg_hover"],
            text_color=pal["text_primary"],
            font=("Segoe UI", 12, "bold"),
            command=self._toggle_play,
        )
        self._vid_play_btn.pack(side="left", padx=(0, 2))
        _b5 = ctk.CTkButton(vid_row, text="↺5", width=30, height=24, fg_color="transparent",
                            hover_color=pal["bg_hover"], text_color=pal["text_secondary"],
                            font=("Segoe UI", 10, "bold"), command=lambda: self.seek_relative(-5.0))
        _f5 = ctk.CTkButton(vid_row, text="5↻", width=30, height=24, fg_color="transparent",
                            hover_color=pal["bg_hover"], text_color=pal["text_secondary"],
                            font=("Segoe UI", 10, "bold"), command=lambda: self.seek_relative(5.0))
        _b5.pack(side="left", padx=(0, 0))
        _f5.pack(side="left", padx=(0, 6))
        attach_tip(_b5, "Back 5 seconds  (←)")
        attach_tip(_f5, "Forward 5 seconds  (→)")

        self._time_lbl = ctk.CTkLabel(
            vid_row, text="00:00 / 00:00", font=("Segoe UI", 11, "bold"), text_color=pal["text_primary"]
        )
        self._time_lbl.pack(side="left", padx=(0, 8))

        self._audio_btn = ctk.CTkButton(
            vid_row,
            text="🔊",
            width=28,
            height=24,
            fg_color="transparent",
            hover_color=pal["bg_hover"],
            text_color=pal["text_primary"],
            font=("Segoe UI", 12),
            command=self._toggle_audio,
        )
        self._audio_btn.pack(side="left", padx=2)

        self._vol_slider = ctk.CTkSlider(
            vid_row,
            from_=0,
            to=100,
            width=78,
            progress_color=pal["accent"],
            button_color=pal["accent"],
            command=self._on_volume_change,
        )
        self._vol_slider.set(self._volume_pct)
        self._vol_slider.pack(side="left", padx=(2, 4))

        self._vol_lbl = ctk.CTkLabel(
            vid_row, text="85%", width=34, font=("Segoe UI", 10), text_color=pal["text_secondary"]
        )
        self._vol_lbl.pack(side="left", padx=(0, 4))

        self._fs_btn = ctk.CTkButton(
            vid_row,
            text="⛶ Full",
            width=62,
            height=24,
            fg_color=pal["bg_elevated"],
            hover_color=pal["bg_hover"],
            text_color=pal["text_primary"],
            font=("Segoe UI", 10, "bold"),
            command=self.toggle_fullscreen,
        )
        self._fs_btn.pack(side="right", padx=(4, 0))

        self._pip_btn = ctk.CTkButton(
            vid_row,
            text="🗗 PiP",
            width=54,
            height=24,
            fg_color=pal["bg_elevated"],
            hover_color=pal["bg_hover"],
            text_color=pal["text_primary"],
            font=("Segoe UI", 10, "bold"),
            command=self.toggle_pip,
        )
        self._pip_btn.pack(side="right", padx=3)

        self._speed_btn = ctk.CTkButton(
            vid_row,
            text="⚡ Speed 1.0x",
            width=96,
            height=24,
            fg_color=pal["bg_elevated"],
            hover_color=pal["bg_hover"],
            text_color=pal["accent"],
            font=("Segoe UI", 10, "bold"),
            command=self._cycle_speed,
        )
        self._speed_btn.pack(side="right", padx=3)

        self._zoom_btn = ctk.CTkButton(
            vid_row,
            text="🔍 Zoom 100%",
            width=108,
            height=24,
            fg_color=pal["bg_elevated"],
            hover_color=pal["bg_hover"],
            text_color=pal["text_secondary"],
            font=("Segoe UI", 10, "bold"),
            command=self.reset_zoom,
        )
        self._zoom_btn.pack(side="right", padx=3)
        attach_tip(self._zoom_btn, "Picture zoom. Scroll the mouse wheel on the video to zoom in, drag to move. Click here to reset to 100%.")
        attach_tip(self._speed_btn, "Playback speed — click to cycle 0.5x / 1x / 1.5x / 2x")
        attach_tip(self._pip_btn, "Small floating player (Picture-in-Picture)")
        attach_tip(self._fs_btn, "Full screen  (double-click the video)")

        # Video host fills remaining space neatly
        self._compact_layout = True
        self._apply_layout()
        self._stage.bind("<Configure>", lambda _e: self._fit_stage())
        self.bind("<Configure>", lambda _e: self._schedule_fit(), add="+")

        self._video_host = tk.Frame(self._video_box, bg="#050505", bd=0, highlightthickness=0)
        self._video_host.pack(fill="both", expand=True, padx=2, pady=2)
        self._video_host.bind("<Configure>", self._on_host_resize)
        self._video_host.bind("<MouseWheel>", self._on_video_wheel)
        self._video_host.bind("<ButtonPress-1>", self._on_video_press)
        self._video_host.bind("<B1-Motion>", self._on_video_drag)
        self._video_host.bind("<ButtonRelease-1>", self._on_video_release)
        self._video_host.bind("<Double-Button-1>", lambda _e: self.toggle_fullscreen())
        self._video_host.bind("<Button-3>", lambda _e: self.reset_zoom())
        self._video_host.bind("<Motion>", lambda _e: self._bump_fs_controls())
        self.bind("<Motion>", lambda _e: self._bump_fs_controls())

        self._missing_lbl = tk.Label(
            self._video_host,
            text="Loading MPC-HC Hardware Player...",
            bg="#050505",
            fg="#808080",
            font=("Segoe UI", 12),
        )
        self._missing_lbl.place(relx=0.5, rely=0.5, anchor="center")

    def _on_vid_prog_click(self, event: tk.Event) -> None:
        w = max(1, int(self._vid_prog_cv.winfo_width() or 1))
        frac = max(0.0, min(1.0, event.x / float(w)))
        sec = frac * max(0.1, self._duration)
        self._timeline.set_current(sec)
        self._on_timeline_seek(sec)

    def _draw_vid_progress(self, sec: float) -> None:
        try:
            cv = self._vid_prog_cv
            w = max(20, int(cv.winfo_width() or 300))
            h = max(4, int(cv.winfo_height() or 6))
            frac = max(0.0, min(1.0, sec / max(0.1, self._duration)))
            px = max(0, min(w, int(round(w * frac))))
            cv.delete("all")
            cv.create_rectangle(0, 1, w, h - 1, fill=self._pal["bg_elevated"], outline="")
            if px > 0:
                cv.create_rectangle(0, 1, px, h - 1, fill=self._pal["accent"], outline="")
            cv.create_oval(px - 4, 0, px + 4, h, fill="#FFFFFF", outline="")
        except Exception:
            pass

    def _toggle_wave(self) -> None:
        self._wave_on = not self._wave_on
        self._timeline.set_wave_visible(self._wave_on)
        self._wave_btn.configure(
            text_color=self._pal["text_secondary"] if self._wave_on else "#EF4444",
            text="〰 Wave" if self._wave_on else "〰 Off",
        )

    def _toggle_trim_drawer(self) -> None:
        self._trim_expanded = not self._trim_expanded
        self._timeline.set_trim_visible(self._trim_expanded)
        self._apply_layout()
        if self._trim_expanded:
            self._trim_toggle_btn.configure(fg_color=self._pal["accent"], text_color=self._pal["accent_text"])
        else:
            self._trim_toggle_btn.configure(fg_color=self._pal["bg_elevated"], text_color=self._pal["text_primary"])
        self.sync_resize_now()

    def apply_palette(self, pal: dict[str, str]) -> None:
        self._pal = pal
        try:
            self.configure(fg_color=pal["bg_base"])
            self._top_bar.configure(fg_color=pal["bg_surface"])
            self._title_lbl.configure(text_color=pal["text_primary"])
            self._tl_box.configure(fg_color=pal["timeline_bg"])
            self._timeline.set_palette(pal)
            self._ctrl_bar.configure(fg_color=pal["bg_surface"])
            self._trim_drawer.configure(fg_color=pal["bg_surface"])
            self._vid_bar.configure(fg_color=pal["bg_sidebar"])
            self._vid_prog_cv.configure(bg=pal["bg_base"])
            self._draw_vid_progress(self._current_sec)
            self._play_btn.configure(fg_color=pal["accent"], hover_color=pal["accent_hover"], text_color=pal["accent_text"])
            self._trim_btn.configure(fg_color=pal["accent"], hover_color=pal["accent_hover"], text_color=pal["accent_text"])
            self._vol_slider.configure(progress_color=pal["accent"], button_color=pal["accent"])
            self._speed_btn.configure(text_color=pal["accent"])
            self._status_lbl.configure(text_color=pal["accent"])
            self._range_lbl.configure(text_color=pal["accent"])
            self._time_lbl.configure(text_color=pal["text_primary"])
        except Exception:
            pass
        self._sync_cut_btn()

    # ------------------------------------------------------------------ Non-Blocking Win32 IPC
    def _ensure_wndproc_hook(self) -> None:
        if self._ipc_hwnd:
            return

        def ipc_loop() -> None:
            def py_wndproc(hwnd, msg, wparam, lparam):
                if msg == WM_COPYDATA and lparam:
                    try:
                        cds = ctypes.cast(lparam, ctypes.POINTER(_COPYDATASTRUCT)).contents
                        txt = (
                            ctypes.wstring_at(cds.lpData, cds.cbData // 2).rstrip("\x00")
                            if cds.cbData >= 2
                            else ""
                        )
                        self._handle_mpc_message(cds.dwData, txt)
                        return 1
                    except Exception:
                        pass
                return _user32.DefWindowProcW(hwnd, msg, wparam, lparam)

            self._wndproc_cb = _WNDPROC(py_wndproc)
            hinst = _kernel32.GetModuleHandleW(None)
            cls_name = f"ClipVaultMPCIPC_{id(self)}"
            wc = _WNDCLASSEXW()
            wc.cbSize = ctypes.sizeof(_WNDCLASSEXW)
            wc.lpfnWndProc = self._wndproc_cb
            wc.hInstance = hinst
            wc.lpszClassName = cls_name
            _user32.RegisterClassExW(ctypes.byref(wc))

            hwnd_msg = wt.HWND(-3)
            self._ipc_hwnd = int(
                _user32.CreateWindowExW(
                    0, cls_name, "ClipVaultIPC", 0, 0, 0, 0, 0, hwnd_msg, None, hinst, None
                )
            )
            self._ipc_ready.set()

            msg = wt.MSG()
            while _user32.GetMessageW(ctypes.byref(msg), None, 0, 0) > 0:
                _user32.TranslateMessage(ctypes.byref(msg))
                _user32.DispatchMessageW(ctypes.byref(msg))

        self._ipc_thread = threading.Thread(target=ipc_loop, daemon=True, name="MPC-IPC")
        self._ipc_thread.start()
        self._ipc_ready.wait(timeout=2.0)

    def _ipc_cmd_worker(self) -> None:
        while not self._stop_worker.is_set():
            try:
                item = self._cmd_queue.get(timeout=0.25)
            except queue.Empty:
                if self._playing and self._mpc_hwnd and _user32.IsWindow(self._mpc_hwnd):
                    self._send_mpc_timeout(CMD_GETCURRENTPOSITION, "")
                continue

            kind = item[0]
            if kind in ("resize", "refit"):
                # Collapse rapid resize/refit bursts into a single final operation (prevents 2s stutter)
                last_item = item
                while True:
                    try:
                        nxt = self._cmd_queue.get_nowait()
                        if nxt[0] in ("resize", "refit"):
                            if last_item[0] == "refit" and nxt[0] == "resize":
                                last_item = ("refit", nxt[1])
                            else:
                                last_item = nxt
                        else:
                            self._cmd_queue.put(nxt)
                            break
                    except queue.Empty:
                        break
                kind, host_hwnd = last_item[0], last_item[1]
                if kind == "refit":
                    hwnd = self._mpc_hwnd
                    if hwnd and _user32.IsWindow(hwnd):
                        _user32.PostMessageW(hwnd, WM_COMMAND, MPC_VIEW_VF_FROMINSIDE, 0)
                self._do_resize_worker(host_hwnd, frame_changed=False)
            elif kind == "cmd":
                self._send_mpc_timeout(item[1], item[2])
            elif kind == "attach":
                self._do_attach_worker(item[1])

    def _send_mpc_timeout(self, cmd_id: int, data: str = "") -> None:
        hwnd = self._mpc_hwnd
        if not hwnd or not _user32.IsWindow(hwnd):
            return
        res = ctypes.c_size_t(0)
        if data:
            buf = ctypes.create_unicode_buffer(data)
            cds = _COPYDATASTRUCT(cmd_id, ctypes.sizeof(buf), ctypes.addressof(buf))
        else:
            cds = _COPYDATASTRUCT(cmd_id, 0, 0)
        _user32.SendMessageTimeoutW(
            hwnd,
            WM_COPYDATA,
            self._ipc_hwnd,
            ctypes.addressof(cds),
            SMTO_ABORTIFHUNG,
            80,
            ctypes.byref(res),
        )

    def _queue_cmd(self, cmd_id: int, data: str = "") -> None:
        self._cmd_queue.put(("cmd", cmd_id, data))

    def _handle_mpc_message(self, cmd_id: int, data: str) -> None:
        if cmd_id == CMD_CONNECT:
            try:
                hwnd = int(data)
            except ValueError:
                return
            self._mpc_hwnd = hwnd
            self._post_ui(self._schedule_attach)
        elif cmd_id == CMD_PLAYMODE:
            is_play = data.strip() == "0"
            self._playing = is_play
            self._post_ui(lambda p=is_play: self._on_mpc_playmode_changed(p))
        elif cmd_id == CMD_NOWPLAYING:
            parts = data.split("|")
            if len(parts) >= 5:
                try:
                    dur = float(parts[-1])
                    if dur > 0.1:
                        self._duration = dur
                        self._post_ui(lambda d=dur: self._on_duration_received(d))
                except ValueError:
                    pass
        elif cmd_id == CMD_CURRENTPOSITION:
            try:
                sec = max(0.0, float(data))
                if self._scrubbing:
                    return
                self._current_sec = sec
                self._post_ui(lambda s=sec: self._update_pos_ui(s))
            except ValueError:
                pass

    def _schedule_attach(self) -> None:
        if not self._mpc_hwnd:
            return
        if self._video_revealed:
            self._missing_lbl.place_forget()
        host_hwnd = self._video_host.winfo_id()
        self._cmd_queue.put(("attach", host_hwnd))

    def _compute_zoom_rect(self, host_w: int, host_h: int) -> tuple[int, int, int, int]:
        z = max(1.0, min(5.0, float(self._zoom)))
        if z <= 1.001:
            return 0, 0, host_w, host_h
        zw = int(round(host_w * z))
        zh = int(round(host_h * z))
        max_x = max(0, zw - host_w)
        max_y = max(0, zh - host_h)
        px = -int(round(self._pan_rx * max_x))
        py = -int(round(self._pan_ry * max_y))
        return px, py, zw, zh

    def _do_resize_worker(self, host_hwnd: int, frame_changed: bool = False) -> None:
        hwnd = self._mpc_hwnd
        if not hwnd or not _user32.IsWindow(hwnd) or not host_hwnd:
            return
        rc = wt.RECT()
        _user32.GetClientRect(host_hwnd, ctypes.byref(rc))
        hw = max(120, int(rc.right - rc.left))
        hh = max(120, int(rc.bottom - rc.top))
        x, y, w, h = self._compute_zoom_rect(hw, hh)
        bounds = (x, y, w, h)
        if not frame_changed and self._last_mpc_bounds == bounds:
            return
        self._last_mpc_bounds = bounds
        flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS | SWP_NOCOPYBITS
        if frame_changed:
            flags |= SWP_FRAMECHANGED
        _user32.SetWindowPos(hwnd, None, x, y, w, h, flags)

    def _do_attach_worker(self, host_hwnd: int) -> None:
        hwnd = self._mpc_hwnd
        if not hwnd or not _user32.IsWindow(hwnd):
            return
        _suppress_lav_tray_icons()
        style = _user32.GetWindowLongW(hwnd, GWL_STYLE)
        style = (style & ~(WS_CAPTION | WS_THICKFRAME | WS_BORDER)) | WS_CHILD
        _user32.SetWindowLongW(hwnd, GWL_STYLE, style)
        _user32.SetMenu(hwnd, 0)
        _user32.SetParent(hwnd, host_hwnd)
        if not self._video_revealed:
            _user32.ShowWindow(hwnd, 0)  # keep MPC's logo/black splash hidden until the first frame
        # Lock MPC-HC mouse hits so video cannot fly/drag out of place; _video_host handles zoom/pan/click cleanly
        _user32.EnableWindow(hwnd, 0)
        _user32.PostMessageW(hwnd, WM_COMMAND, MPC_VIEW_PRESET_MINIMAL, 0)
        _user32.PostMessageW(hwnd, WM_COMMAND, MPC_VIEW_VF_FROMINSIDE, 0)
        self._do_resize_worker(host_hwnd, frame_changed=True)
        self._apply_mpc_volume_async()
        # Re-apply Fit-Inside after MPC finishes parsing video dimensions
        self.after(140, lambda hh=host_hwnd: self._cmd_queue.put(("refit", hh)))
        self.after(420, lambda hh=host_hwnd: self._cmd_queue.put(("refit", hh)))

    def _clip_aspect(self) -> float:
        c = self._clip
        try:
            if c is not None and c.width > 0 and c.height > 0:
                return max(0.4, min(3.5, c.width / c.height))
        except Exception:
            pass
        return 16 / 9

    def _schedule_fit(self) -> None:
        if getattr(self, "_fit_job", None) is not None:
            return
        self._fit_job = self.after(30, self._run_fit)

    def _run_fit(self) -> None:
        self._fit_job = None
        self._fit_stage()

    def _apply_layout(self) -> None:
        """Lay the player out like YouTube: picture first, its control bar glued underneath,
        then the cut toolbar and timeline. Fullscreen/PiP keep the old fill-the-window layout."""
        widgets = [self._top_bar, self._stage, self._vid_bar, self._ctrl_bar, self._tl_box, self._trim_drawer]
        if self._tracks_panel is not None:
            widgets.append(self._tracks_panel)
        for w in widgets:
            try:
                w.pack_forget()
            except Exception:
                pass
        hidden = self._fs_controls_hidden
        show_bars = (not self._is_pip) and (not hidden)
        if not hidden:
            self._top_bar.pack(side="top", fill="x")
        self._compact_layout = show_bars
        if self._compact_layout:
            self._stage.pack(side="top", fill="x", padx=12, pady=(8, 2))
            self._vid_bar.pack(side="top", fill="x", padx=12, pady=(0, 4))
            self._ctrl_bar.pack(side="top", fill="x", padx=12, pady=(0, 4))
            if self._trim_expanded:
                self._trim_drawer.pack(side="top", fill="x", padx=12, pady=(0, 4))
            self._tl_box.pack(side="top", fill="x", padx=12, pady=(0, 6))
            if self._tracks_panel is not None:
                self._tracks_panel.pack(side="top", fill="x", padx=12, pady=(0, 8))
        else:
            if show_bars:
                self._tl_box.pack(side="bottom", fill="x", padx=12, pady=(0, 8))
                self._ctrl_bar.pack(side="bottom", fill="x", padx=12, pady=(0, 4))
                if self._trim_expanded:
                    self._trim_drawer.pack(side="bottom", fill="x", padx=12, pady=(0, 4))
                self._vid_bar.pack(side="bottom", fill="x", padx=12, pady=(0, 4))
            self._stage.pack(side="top", fill="both", expand=True, padx=12, pady=(8, 4))
        self._schedule_fit()

    def _fit_stage(self) -> None:
        """Size the video to the clip's aspect ratio. In the normal layout the stage is exactly
        as tall as the picture, so the control bar sits right under it (no big gaps)."""
        ar = self._clip_aspect()
        try:
            if self._compact_layout:
                total_w = max(320, self.winfo_width() - 24)
                total_h = self.winfo_height()
                if total_h < 200:
                    return
                below = 0
                for w in (self._vid_bar, self._ctrl_bar, self._tl_box):
                    below += w.winfo_reqheight() + 8
                if self._trim_expanded:
                    below += self._trim_drawer.winfo_reqheight() + 4
                if self._tracks_visible and self._tracks_panel is not None:
                    below += self._tracks_panel.winfo_reqheight() + 4
                avail = total_h - self._top_bar.winfo_reqheight() - below - 14
                h = int(round(min(total_w / ar, avail)))
                h = max(160, h)
                w = int(round(h * ar))
                if w > total_w:
                    w = total_w
                    h = int(round(w / ar))
                if int(self._stage.cget("height")) != h:
                    self._stage.configure(height=h)
            else:
                sw = max(160, self._stage.winfo_width())
                sh = max(120, self._stage.winfo_height())
                w = sw
                h = int(round(w / ar))
                if h > sh:
                    h = sh
                    w = int(round(h * ar))
        except Exception:
            return
        # CTk widgets reject width/height in place(); size them through configure() instead.
        try:
            self._video_box.configure(width=max(160, w), height=max(90, h))
            self._video_box.place(relx=0.5, rely=0.5, anchor="center")
        except Exception:
            pass

    def _on_host_resize(self, _event=None) -> None:
        if not self._mpc_hwnd:
            return
        if self._resize_debounce_id is not None:
            try:
                self.after_cancel(self._resize_debounce_id)
            except Exception:
                pass
        # Coalesce Configure storms (fullscreen/PiP toggle) into one smooth GPU swapchain resize
        self._resize_debounce_id = self.after(16, self.sync_resize_now)

    def _show_loading_poster(self, clip: ClipInfo) -> None:
        """While MPC opens, show the clip's own thumbnail instead of a black box."""
        try:
            tp = clip.thumb_path
            if tp and Path(tp).is_file():
                from PIL import ImageTk

                w = max(320, int(self._video_box.cget("width")) - 8)
                h = max(180, int(self._video_box.cget("height")) - 8)
                im = Image.open(tp).convert("RGB")
                im.thumbnail((w, h))
                self._poster = ImageTk.PhotoImage(im)
                self._missing_lbl.configure(image=self._poster, text="")
                self._missing_lbl.place(relx=0.5, rely=0.5, anchor="center")
                return
        except Exception:
            pass
        try:
            self._missing_lbl.configure(image="", text="Opening…")
            self._missing_lbl.place(relx=0.5, rely=0.5, anchor="center")
        except Exception:
            pass

    def _hide_video_until_ready(self) -> None:
        """Hide MPC while it opens a clip so the user never sees its logo / a black flash."""
        self._video_revealed = False
        hwnd = self._mpc_hwnd
        if hwnd and _user32.IsWindow(hwnd):
            _user32.ShowWindow(hwnd, 0)
        if self._reveal_job is not None:
            try:
                self.after_cancel(self._reveal_job)
            except Exception:
                pass
        self._reveal_job = self.after(2600, self._reveal_video)  # safety net

    def _reveal_video(self) -> None:
        self._reveal_job = None
        self._video_revealed = True
        hwnd = self._mpc_hwnd
        if hwnd and _user32.IsWindow(hwnd):
            _user32.ShowWindow(hwnd, 5)
            try:
                self._missing_lbl.place_forget()
                self._missing_lbl.configure(image="")
            except Exception:
                pass

    def _on_duration_received(self, dur: float) -> None:
        if not self._video_revealed:
            if self._reveal_job is not None:
                try:
                    self.after_cancel(self._reveal_job)
                except Exception:
                    pass
            self._reveal_job = self.after(140, self._reveal_video)
        # Never wipe [Start / End] / cut segments if CMD_NOWPLAYING fires again during playback!
        if not self._duration_locked or abs(dur - self._duration) > 1.0:
            self._duration = dur
            self._timeline.set_duration(dur, reset_markers=not self._duration_locked)
            self._duration_locked = True
            if not self._cut_segments:
                s, e = self._timeline.get_range()
                self._on_range_changed(s, e)
        # Re-fit MPC-HC video inside host frame once MPC finishes loading stream dimensions
        if self._mpc_hwnd:
            host_hwnd = self._video_host.winfo_id()
            self._cmd_queue.put(("refit", host_hwnd))
            self.after(300, lambda hh=host_hwnd: self._cmd_queue.put(("refit", hh)))
        self._update_pos_ui(self._current_sec)
        self._apply_mpc_volume_async()

    def _update_pos_ui(self, sec: float) -> None:
        self._timeline.set_current(sec)
        self._draw_vid_progress(sec)
        txt = f"{format_duration(sec)} / {format_duration(self._duration)}"
        if txt != self._last_time_text:
            self._last_time_text = txt
            self._time_lbl.configure(text=txt)

    # ------------------------------------------------------------------ Load / Playback / Multi-Track
    def _on_mpc_playmode_changed(self, is_play: bool) -> None:
        self._play_btn.configure(text="⏸" if is_play else "▶")
        try:
            self._vid_play_btn.configure(text="⏸" if is_play else "▶")
        except Exception:
            pass
        if not is_play and self.live_mixer.is_running:
            self.live_mixer.stop()
        elif is_play:
            self._ensure_live_audio()

    def reset_zoom(self) -> None:
        self._zoom = 1.0
        self._pan_rx = 0.5
        self._pan_ry = 0.5
        self._update_zoom_badge()
        if self._mpc_hwnd:
            self._cmd_queue.put(("resize", self._video_host.winfo_id()))

    def _update_zoom_badge(self) -> None:
        pct = int(round(self._zoom * 100))
        if self._zoom > 1.01:
            self._zoom_btn.configure(
                text=f"🔍 Zoom {pct}% ↺",
                fg_color="#5A4212",
                hover_color="#785818",
                text_color="#FDE68A",
            )
        else:
            self._zoom_btn.configure(
                text="🔍 Zoom 100%",
                fg_color="#2A2A2A",
                hover_color="#3A3A3A",
                text_color="#B8B8B8",
            )

    def _on_video_wheel(self, event) -> None:
        if not self._mpc_hwnd:
            return
        hw = max(120, self._video_host.winfo_width())
        hh = max(120, self._video_host.winfo_height())
        old_z = self._zoom
        factor = 1.2 if event.delta > 0 else (1.0 / 1.2)
        new_z = max(1.0, min(5.0, old_z * factor))
        if new_z < 1.06:
            new_z = 1.0

        # Anchor zoom onto cursor position (event.x, event.y)
        old_zw, old_zh = hw * old_z, hh * old_z
        old_px = -self._pan_rx * max(0.0, old_zw - hw)
        old_py = -self._pan_ry * max(0.0, old_zh - hh)
        vx = max(0.0, min(1.0, (event.x - old_px) / max(1.0, old_zw)))
        vy = max(0.0, min(1.0, (event.y - old_py) / max(1.0, old_zh)))

        self._zoom = new_z
        if new_z <= 1.001:
            self._pan_rx = 0.5
            self._pan_ry = 0.5
        else:
            new_zw, new_zh = hw * new_z, hh * new_z
            new_max_x = max(1.0, new_zw - hw)
            new_max_y = max(1.0, new_zh - hh)
            new_px = event.x - vx * new_zw
            new_py = event.y - vy * new_zh
            self._pan_rx = max(0.0, min(1.0, -new_px / new_max_x))
            self._pan_ry = max(0.0, min(1.0, -new_py / new_max_y))

        self._update_zoom_badge()
        self._cmd_queue.put(("resize", self._video_host.winfo_id()))

    def _on_video_press(self, event) -> None:
        self._drag_origin = (event.x, event.y, self._pan_rx, self._pan_ry)
        self._dragged = False

    def _on_video_drag(self, event) -> None:
        if self._drag_origin is None or self._zoom <= 1.01:
            return
        sx, sy, start_rx, start_ry = self._drag_origin
        dx = event.x - sx
        dy = event.y - sy
        if abs(dx) > 4 or abs(dy) > 4:
            self._dragged = True
        hw = max(120, self._video_host.winfo_width())
        hh = max(120, self._video_host.winfo_height())
        max_x = max(1.0, hw * self._zoom - hw)
        max_y = max(1.0, hh * self._zoom - hh)
        self._pan_rx = max(0.0, min(1.0, start_rx - dx / max_x))
        self._pan_ry = max(0.0, min(1.0, start_ry - dy / max_y))
        self._cmd_queue.put(("resize", self._video_host.winfo_id()))

    def _on_video_release(self, _event) -> None:
        was_dragged = self._dragged
        self._drag_origin = None
        self._dragged = False
        if not was_dragged and self._clip:
            self._toggle_play()

    def load_clip(self, clip: ClipInfo, auto_play: bool = True) -> None:
        self.live_mixer.stop()
        self._live_mix_mode = False
        if self._tracks_panel is not None:
            self._close_tracks_popover()
        self._tracks = []
        self._track_regions.clear()
        if self._audio_studio_win is not None and self._audio_studio_win.winfo_exists():
            try:
                self._audio_studio_win.destroy()
            except Exception:
                pass
            self._audio_studio_win = None
        self._duration_locked = False
        self._cut_segments.clear()
        self._open_start = None
        self._sel_seg = None
        self._markers: list[float] = list(clip.markers or get_clip_markers(clip.path))
        self._zoom = 1.0
        self._pan_rx = 0.5
        self._pan_ry = 0.5
        self._update_zoom_badge()
        self._clip = clip
        self._current_sec = 0.0
        self._duration = max(1.0, clip.duration_sec or 1.0)
        self._last_mpc_bounds = None
        short_name = clip.name[:22] + ("…" if len(clip.name) > 22 else "")
        self._title_lbl.configure(
            text=f"{clip.game} • {short_name} ({format_size(clip.size_bytes)})"
        )
        self._status_lbl.configure(text="")
        self._timeline.set_duration(self._duration, reset_markers=True)
        self._timeline.set_markers(self._markers)
        self._refresh_cut_ui()
        self._fit_stage()
        self._update_pos_ui(0.0)

        # Inspect clip audio tracks, extract cached waveform & scrub preview frames in background
        def probe_tracks() -> None:
            tracks = inspect_audio_tracks(clip.path)
            self._post_ui(lambda: self._populate_audio_tracks(tracks, clip))
            peaks = extract_audio_waveform(clip.path, bins=420)
            if peaks and self._clip and str(self._clip.path) == str(clip.path):
                self._post_ui(lambda p=peaks: self._timeline.set_waveform(p))
            frames = extract_hover_scrub_frames(clip.path, count=12)
            if frames and self._clip and str(self._clip.path) == str(clip.path):
                self._post_ui(lambda fl=frames: self._set_scrub_frames(fl))

        self._scrub_frames = []
        self._scrub_img_cache.clear()
        self._timeline.set_waveform([])
        self._timeline.set_filmstrip([])
        self._hide_scrub_preview()
        self._speed_idx = 1
        self._speed_btn.configure(text="⚡ Speed 1.0x")
        threading.Thread(target=probe_tracks, daemon=True).start()

        mpc_exe = self.cfg.mpc_path
        if not Path(mpc_exe).is_file():
            self._missing_lbl.configure(
                text="MPC-HC not installed. Open Setup Wizard in Settings to install K-Lite / MPC-HC."
            )
            self._missing_lbl.place(relx=0.5, rely=0.5, anchor="center")
            return

        self._ensure_wndproc_hook()

        if self._mpc_proc is not None and self._mpc_proc.poll() is None and self._mpc_hwnd and _user32.IsWindow(self._mpc_hwnd):
            self._hide_video_until_ready()
            self._show_loading_poster(clip)
            self._queue_cmd(CMD_OPENFILE, str(clip.path))
            if not auto_play:
                self.after(250, lambda: self._queue_cmd(CMD_PAUSE))
            self._playing = auto_play
            self._play_btn.configure(text="⏸" if auto_play else "▶")
            self._vid_play_btn.configure(text="⏸" if auto_play else "▶")
            self.update_idletasks()
            hh = self._video_host.winfo_id()
            self._cmd_queue.put(("refit", hh))
            self.after(220, lambda h=hh: self._cmd_queue.put(("refit", h)))
        else:
            self._mpc_hwnd = 0
            self._show_loading_poster(clip)
            self._video_revealed = False
            self._reveal_job = self.after(3500, self._reveal_video)  # safety net
            self._mpc_proc = subprocess.Popen(
                [mpc_exe, str(clip.path), "/new", "/nofocus", "/slave", str(self._ipc_hwnd)],
                creationflags=subprocess.CREATE_NO_WINDOW,
            )
            self._playing = auto_play
            self._play_btn.configure(text="⏸" if auto_play else "▶")
            self._vid_play_btn.configure(text="⏸" if auto_play else "▶")
            if not auto_play:
                self.after(700, lambda: self._queue_cmd(CMD_PAUSE))

    def _close_tracks_popover(self) -> None:
        """Close the docked Audio Studio panel (name kept for the many callers)."""
        was = self._tracks_visible
        self._tracks_visible = False
        if self._tracks_panel is not None:
            try:
                self._tracks_panel.destroy()
            except Exception:
                pass
            self._tracks_panel = None
        try:
            self._tracks_btn.configure(
                fg_color=self._pal["bg_elevated"], text_color=self._pal["text_primary"]
            )
        except Exception:
            pass
        if was:
            self._apply_layout()

    def _toggle_tracks_drawer(self) -> None:
        if self._tracks_visible:
            self._close_tracks_popover()
            return
        if not self._clip or not self._tracks:
            self._flash("No audio tracks in this clip", "#EF4444")
            return
        self._open_audio_studio()

    def _effective_gains(self) -> list[float]:
        solo_any = any(tc["state"].get("solo") for tc in self._track_controls)
        out = []
        for tc in self._track_controls:
            st = tc["state"]
            if st["muted"] or (solo_any and not st.get("solo")):
                out.append(0.0)
            else:
                out.append(st["gain"])
        return out

    def _activate_live_mix_mode(self) -> None:
        self._live_mix_mode = True
        self._apply_mpc_volume_async()  # Mutes MPC-HC so LiveAudioMixer handles audio cleanly
        self._sync_live_mixer_gains()
        self._ensure_live_audio()

    def _ensure_live_audio(self) -> None:
        """Make sure sound is always audible while playing.

        MPC-HC is muted while the live mixer drives the tracks, so if the mixer is not
        running (never started, died, or the sound device failed) we start it, and if it
        keeps failing we hand sound back to MPC-HC instead of staying silent.
        """
        if not (self._playing and self._clip and self._live_mix_mode and self._track_controls):
            return
        if self._scrubbing:
            return
        if self.live_mixer.is_running:
            return
        if getattr(self.live_mixer, "failed", False):
            self._leave_live_mix_mode()
            return
        self.live_mixer.start(self._clip.path, len(self._track_controls), start_sec=self._current_sec)
        self.after(900, self._audio_watchdog)

    def _audio_watchdog(self) -> None:
        if not (self._playing and self._clip and self._live_mix_mode):
            return
        if self.live_mixer.is_running:
            self.after(1500, self._audio_watchdog)
            return
        if getattr(self.live_mixer, "failed", False):
            self._leave_live_mix_mode()
        elif self._current_sec < max(0.0, self._duration - 0.6):
            self._ensure_live_audio()

    def _leave_live_mix_mode(self) -> None:
        """Fallback: give sound back to MPC-HC (first audio track) so a clip is never silent."""
        self._live_mix_mode = False
        self.live_mixer.failed = False
        self._apply_mpc_volume_async()
        try:
            self._status_lbl.configure(text="Playing the main audio track (mixer unavailable)")
        except Exception:
            pass

    def _sync_live_mixer_gains(self) -> None:
        gains = self._effective_gains()
        self.live_mixer.set_gains(gains)
        self.live_mixer.set_track_regions(self._track_regions)
        self.live_mixer.set_master(self._volume_pct / 100.0, not self._audio_enabled)

    def _open_audio_studio(self) -> None:
        if not self._clip or not self._tracks:
            return
        if self._tracks_panel is not None:
            return
        if not self._live_mix_mode and self._track_controls:
            self._activate_live_mix_mode()
        self._tracks_visible = True
        self._tracks_btn.configure(fg_color=self._pal["accent_soft"], text_color=self._pal["accent"])
        self._tracks_panel = AudioStudioWindow(
            self,
            clip=self._clip,
            duration_sec=self._duration,
            tracks=self._tracks,
            track_labels=self.cfg.track_labels,
            track_controls=self._track_controls,
            track_regions=self._track_regions,
            get_current_sec=lambda: self._current_sec,
            on_seek=self._on_timeline_seek,
            on_toggle_play=self._toggle_play,
            on_sync_audio=self._sync_live_mixer_gains,
            on_export_mix=self._save_audio_mix,
            is_playing_fn=lambda: self._playing,
            on_close=self._close_tracks_popover,
        )
        self._apply_layout()

    def _populate_audio_tracks(self, tracks: list[dict], clip: ClipInfo) -> None:
        if self._clip is None or str(self._clip.path) != str(clip.path):
            return
        self._tracks = list(tracks)
        for c in self._tracks_inner.winfo_children():
            c.destroy()
        self._track_controls.clear()

        hdr = ctk.CTkFrame(self._tracks_inner, fg_color="transparent")
        hdr.pack(fill="x", pady=(0, 4))
        ctk.CTkLabel(
            hdr,
            text=f"Live Audio Mixer ({len(tracks)} tracks) — Adjust PC / Discord / Game / Mic",
            font=("Segoe UI", 11, "bold"),
            text_color="#76B900",
        ).pack(side="left")

        ctk.CTkButton(
            hdr,
            text="💾 Export MP4 Mix (+Trim)",
            width=180,
            height=26,
            fg_color="#76B900",
            hover_color="#5E9400",
            text_color="#0E1703",
            font=("Segoe UI", 11, "bold"),
            command=self._save_audio_mix,
        ).pack(side="right")

        if tracks:
            ctk.CTkButton(
                hdr,
                text="🎛 Advanced Audio Timeline",
                width=185,
                height=26,
                fg_color="#2A2A34",
                hover_color="#3B3B48",
                text_color="#E0E4FF",
                font=("Segoe UI", 11, "bold"),
                command=self._open_audio_studio,
            ).pack(side="right", padx=(0, 8))

        if not tracks:
            self._tracks_btn.configure(text="🔊 Audio (0)")
            return

        self._tracks_btn.configure(text=f"🔊 Audio ({len(tracks)})")
        for _idx, _tr in enumerate(tracks):
            self._track_controls.append({"state": {"gain": 1.0, "muted": False}})

        # Automatically enable Live Multi-Track Audio whenever clip has >1 track
        if len(tracks) > 1 or self._tracks_visible:
            self._activate_live_mix_mode()
        if self._tracks_visible and self._tracks_panel is None:
            self._open_audio_studio()

    def _save_audio_mix(self) -> None:
        if not self._clip or not self._track_controls:
            return
        gains = self._effective_gains()
        if self._cut_segments:
            segments = list(self._cut_segments)
        else:
            s, e = self._timeline.get_range()
            segments = [(s, e)]
        src = self._clip.path
        game_name = self._clip.game
        out = src.with_name(f"{src.stem}_mix_{int(time.time())}.mp4")
        regions_snapshot = {k: list(v) for k, v in self._track_regions.items() if v}

        self.stop_playback()
        self._status_lbl.configure(text=f"Exporting MP4 Mix ({len(segments)} cut)...", text_color="#FBBF24")

        def worker() -> None:
            ok, msg = trim_and_merge_segments(
                src, segments, out, track_gains=gains, track_regions=regions_snapshot or None
            )
            final_clip: ClipInfo | None = None
            if ok:
                p = Path(msg)
                if p.is_file():
                    st = p.stat()
                    final_clip = probe_and_thumbnail(
                        ClipInfo(
                            path=p,
                            name=p.stem,
                            game=game_name,
                            size_bytes=st.st_size,
                            created_at=st.st_mtime,
                        )
                    )
                    save_meta_cache()
            self._post_ui(lambda: self._on_mix_done(ok, msg, final_clip))

        threading.Thread(target=worker, daemon=True).start()

    def _on_mix_done(self, ok: bool, msg: str, final_clip: ClipInfo | None) -> None:
        if ok and final_clip is not None:
            self.on_clip_updated(final_clip)
            self.load_clip(final_clip, auto_play=False)
            self._status_lbl.configure(text="Exported MP4 Mix ✓", text_color="#76B900")
            if self.on_notify:
                self.on_notify(
                    "Exported MP4 Mix ✓",
                    final_clip.name,
                    action_text="Open Clip →",
                    on_action=(lambda c=final_clip: self.on_open_clip(c)) if self.on_open_clip else None,
                )
        else:
            self._status_lbl.configure(text=f"Mix error: {msg[:35]}", text_color="#EF4444")

    # ------------------------------------------------------------------ Copy MP4 & Google Drive
    def _copy_clip_as_mp4(self) -> None:
        if not self._clip:
            return
        clip = self._clip
        gains = self._effective_gains() if self._track_controls else None
        regions = {k: list(v) for k, v in self._track_regions.items() if v} or None
        self._status_lbl.configure(text="Mixing edited audio & preparing MP4...", text_color="#38BDF8")

        def worker() -> None:
            ok, res = convert_to_mp4(clip.path, track_gains=gains, track_regions=regions)
            if ok and isinstance(res, Path):
                copied = copy_file_to_clipboard(res)
                self._post_ui(
                    lambda: self._status_lbl.configure(
                        text="Copied MP4 with all edited audio! Ctrl+V ✓" if copied else "Clipboard error",
                        text_color="#76B900" if copied else "#EF4444",
                    )
                )
            else:
                self._post_ui(
                    lambda: self._status_lbl.configure(text=f"MP4 error: {str(res)[:32]}", text_color="#EF4444")
                )

        threading.Thread(target=worker, daemon=True).start()

    def _upload_to_drive(self) -> None:
        if not self._clip:
            return
        clip = self._clip
        del_after = bool(getattr(self.cfg, "gdrive_delete_after_upload", False))
        if self.gdrive.is_connected():
            self._status_lbl.configure(text="Uploading to Google Drive (0%)...", text_color="#38BDF8")

            def worker() -> None:
                ok, res = self.gdrive.upload_clip(
                    clip.path,
                    clip.game,
                    root_folder_name=self.cfg.gdrive_folder_name,
                    make_shareable=True,
                    on_progress=lambda pct: self._post_ui(
                        lambda p=pct: self._status_lbl.configure(
                            text=f"Uploading Drive ({int(p * 100)}%)...", text_color="#38BDF8"
                        )
                    ),
                )

                def done() -> None:
                    if ok:
                        removed = False
                        if del_after and clip.path.is_file():
                            self.stop_playback(hide_video=True)
                            self._release_capture_safely(async_kill=False)
                            try:
                                clip.path.unlink(missing_ok=True)
                                removed = True
                            except Exception:
                                pass
                        self._status_lbl.configure(
                            text="Uploaded & freed PC space ✓" if removed else "Uploaded to Drive ✓ (Link copied)",
                            text_color="#76B900",
                        )
                        self.clipboard_clear()
                        self.clipboard_append(res)
                        if self.on_notify:
                            self.on_notify(
                                "Google Drive Link Copied ✓",
                                f"Uploaded {clip.name}" + (" & freed PC" if removed else " • Link ready to paste"),
                                action_text="Copy Link" if res else "",
                                on_action=(lambda u=res: (self.clipboard_clear(), self.clipboard_append(u))) if res else None,
                            )
                        if removed:
                            self.on_clip_updated(None)
                            self._handle_back()
                    else:
                        self._status_lbl.configure(text=f"Drive: {res[:35]}", text_color="#EF4444")

                self._post_ui(done)

            threading.Thread(target=worker, daemon=True).start()
        elif self.cfg.gdrive_local_sync_dir and Path(self.cfg.gdrive_local_sync_dir).is_dir():
            self._status_lbl.configure(text="Syncing to Google Drive folder...", text_color="#38BDF8")

            def local_worker() -> None:
                ok, res = sync_clip_to_local_drive(
                    clip.path, clip.game, self.cfg.gdrive_local_sync_dir, self.cfg.gdrive_folder_name
                )
                removed = False
                if ok and del_after and clip.path.is_file():
                    self._post_ui(lambda: self.stop_playback(hide_video=True))
                    self._release_capture_safely(async_kill=False)
                    try:
                        clip.path.unlink(missing_ok=True)
                        removed = True
                    except Exception:
                        pass

                def done_loc() -> None:
                    self._status_lbl.configure(
                        text=("Synced & deleted from PC ✓" if removed else "Synced to Google Drive ✓")
                        if ok
                        else f"Sync error: {res[:30]}",
                        text_color="#76B900" if ok else "#EF4444",
                    )
                    if removed:
                        self.on_clip_updated(None)
                        self._handle_back()

                self._post_ui(done_loc)

            threading.Thread(target=local_worker, daemon=True).start()
        else:
            self._status_lbl.configure(text="Sign in to Google Drive in 'Google Drive Sync' first", text_color="#FBBF24")

    # ------------------------------------------------------------------ Playback Controls
    def resume_video_visibility(self) -> None:
        """Ensure the embedded MPC-HC video child HWND is visible and cleanly fitted after overlay re-open."""
        self._last_mpc_bounds = None
        if self._mpc_hwnd and _user32.IsWindow(self._mpc_hwnd):
            try:
                _user32.ShowWindow(self._mpc_hwnd, 5)  # SW_SHOW
                _user32.InvalidateRect(self._mpc_hwnd, None, True)
                self.update_idletasks()
                self._cmd_queue.put(("refit", self._video_host.winfo_id()))
            except Exception:
                pass

    def stop_playback(self, hide_video: bool = False, release_file: bool = False) -> None:
        self._playing = False
        self.live_mixer.stop()
        if release_file:
            self._release_capture_safely(async_kill=True)
        elif self._mpc_hwnd:
            self._queue_cmd(CMD_PAUSE)
            if hide_video and _user32.IsWindow(self._mpc_hwnd):
                try:
                    _user32.ShowWindow(self._mpc_hwnd, 0)  # SW_HIDE prevents ghost frames on drawer switch
                except Exception:
                    pass
        try:
            self._play_btn.configure(text="▶")
            self._vid_play_btn.configure(text="▶")
        except Exception:
            pass

    def release_clip_handle(self, target_path: Path | None = None) -> None:
        """Synchronously close any active player / mixer process holding target_path so delete/rename succeeds."""
        if target_path is not None and self._clip is not None:
            try:
                if self._clip.path.resolve() != Path(target_path).resolve():
                    return
            except Exception:
                pass
        self._playing = False
        self.live_mixer.stop()
        if self._mpc_proc is not None:
            self._release_capture_safely(async_kill=False)
        if target_path is None or (
            self._clip is not None and str(self._clip.path) == str(target_path)
        ):
            self._clip = None
        try:
            self._play_btn.configure(text="▶")
            self._vid_play_btn.configure(text="▶")
        except Exception:
            pass

    def _release_capture_safely(self, async_kill: bool = True) -> None:
        self._playing = False
        self.live_mixer.stop()
        proc = self._mpc_proc
        self._mpc_proc = None
        self._mpc_hwnd = 0

        def cleanup() -> None:
            if proc is not None and proc.poll() is None:
                try:
                    proc.terminate()
                    proc.wait(timeout=1.5)
                except Exception:
                    try:
                        proc.kill()
                    except Exception:
                        pass

        if async_kill:
            threading.Thread(target=cleanup, daemon=True).start()
        else:
            cleanup()

    def _set_scrub_frames(self, frames: list[Path]) -> None:
        self._scrub_frames = list(frames)
        try:
            self._timeline.set_filmstrip(frames)
        except Exception:
            pass

    def _on_timeline_hover(self, sec: float, canvas_x: int) -> None:
        if self._duration <= 0.1 or not self._scrub_frames:
            return
        ratio = max(0.0, min(0.999, sec / self._duration))
        idx = min(len(self._scrub_frames) - 1, int(ratio * len(self._scrub_frames)))
        cimg = self._scrub_img_cache.get(idx)
        if cimg is None:
            try:
                pil = Image.open(self._scrub_frames[idx])
                cimg = ctk.CTkImage(light_image=pil, dark_image=pil, size=(168, 95))
                self._scrub_img_cache[idx] = cimg
            except Exception:
                return

        if self._scrub_win is None or not self._scrub_win.winfo_exists():
            win = tk.Toplevel(self)
            win.overrideredirect(True)
            win.attributes("-topmost", True)
            win.configure(bg="#3E3E48", padx=1, pady=1)
            box = ctk.CTkFrame(win, fg_color="#1B1B1F", corner_radius=6)
            box.pack()
            self._scrub_lbl = ctk.CTkLabel(box, text="", image=cimg)
            self._scrub_lbl.pack(padx=3, pady=(3, 0))
            self._scrub_ts_lbl = ctk.CTkLabel(
                box, text=format_duration(sec), font=("Segoe UI", 10, "bold"), text_color="#A3E635"
            )
            self._scrub_ts_lbl.pack(pady=(1, 3))
            self._scrub_win = win
        else:
            if self._scrub_lbl:
                self._scrub_lbl.configure(image=cimg)
            if self._scrub_ts_lbl:
                self._scrub_ts_lbl.configure(text=format_duration(sec))

        rx = self._timeline.winfo_rootx() + canvas_x - 86
        ry = self._timeline.winfo_rooty() - 128
        sw = self.winfo_screenwidth()
        rx = max(8, min(sw - 182, rx))
        self._scrub_win.geometry(f"+{rx}+{max(8, ry)}")

    def _hide_scrub_preview(self) -> None:
        if self._scrub_win is not None:
            try:
                self._scrub_win.destroy()
            except Exception:
                pass
            self._scrub_win = None

    def _navigate_adjacent(self, delta: int) -> None:
        if self.on_navigate_clip:
            self.on_navigate_clip(delta)

    def _step_frame(self, direction: int) -> None:
        if not self._clip or not self._mpc_hwnd:
            return
        if self._playing:
            self._toggle_play()
        if direction > 0:
            _user32.PostMessageW(self._mpc_hwnd, WM_COMMAND, MPC_FRAME_STEP, 0)
        else:
            fps = max(24.0, float(self._clip.fps or 60.0))
            self.seek_relative(-1.0 / fps)

    def _cycle_speed(self) -> None:
        self._speed_idx = (self._speed_idx + 1) % len(self._speed_steps)
        rate = self._speed_steps[self._speed_idx]
        self._speed_btn.configure(text=f"⚡ Speed {rate:.1f}x")
        hwnd = self._mpc_hwnd
        if not hwnd or not _user32.IsWindow(hwnd):
            return
        _user32.PostMessageW(hwnd, WM_COMMAND, MPC_RATE_RESET, 0)
        if rate == 0.5:
            _user32.PostMessageW(hwnd, WM_COMMAND, MPC_RATE_DEC, 0)
        elif rate == 1.5:
            _user32.PostMessageW(hwnd, WM_COMMAND, MPC_RATE_INC, 0)
        elif rate == 2.0:
            _user32.PostMessageW(hwnd, WM_COMMAND, MPC_RATE_INC, 0)
            _user32.PostMessageW(hwnd, WM_COMMAND, MPC_RATE_INC, 0)

    def _snap_current_frame(self) -> None:
        if not self._clip:
            return
        clip_path = self._clip.path
        sec = self._current_sec
        self._status_lbl.configure(text="Capturing HD frame...", text_color="#38BDF8")

        def worker() -> None:
            ok, res = capture_video_frame(clip_path, sec)
            def done() -> None:
                if ok and isinstance(res, Path):
                    self._status_lbl.configure(text="Frame copied (Ctrl+V ready) ✓", text_color="#76B900")
                    if self.on_notify:
                        self.on_notify("Snap Copied ✓", f"Saved {res.name} & copied image to clipboard!")
                else:
                    self._status_lbl.configure(text=f"Snap error: {str(res)[:28]}", text_color="#EF4444")
            self._post_ui(done)

        threading.Thread(target=worker, daemon=True).start()

    def _export_discord_menu(self) -> None:
        if not self._clip:
            return
        menu = tk.Menu(
            self,
            tearoff=0,
            bg=theme_engine.tc("#222227"),
            fg=theme_engine.tc("#F5F5F7"),
            activebackground=theme_engine.tc("#5865F2"),
            activeforeground=theme_engine.tc("#FFFFFF"),
            bd=0,
            relief="flat",
            font=("Segoe UI", 10),
        )
        menu.add_command(
            label="💬  Compress to < 10 MB (Discord Free) + Copy",
            command=lambda: self._run_discord_export(9.2),
        )
        menu.add_command(
            label="⚡  Compress to < 25 MB (Boosted) + Copy",
            command=lambda: self._run_discord_export(23.5),
        )
        menu.add_command(
            label="🚀  Compress to < 50 MB (Nitro) + Copy",
            command=lambda: self._run_discord_export(46.0),
        )
        bx = self._top_bar.winfo_rootx() + self._top_bar.winfo_width() - 260
        by = self._top_bar.winfo_rooty() + 48
        try:
            menu.tk_popup(bx, by)
        finally:
            try:
                menu.grab_release()
            except Exception:
                pass

    def _run_discord_export(self, target_mb: float) -> None:
        if not self._clip:
            return
        clip = self._clip
        gains = self._effective_gains() if self._track_controls else None
        regions = {k: list(v) for k, v in self._track_regions.items() if v} or None
        MP4_EXPORT_DIR.mkdir(parents=True, exist_ok=True)
        tag = "10mb" if target_mb < 15 else "50mb"
        out = MP4_EXPORT_DIR / f"{clip.path.stem}_discord_{tag}.mp4"
        self._status_lbl.configure(text=f"Mixing edited audio & compressing (<{int(target_mb + 1)}MB)...", text_color="#818CF8")
        if self.on_notify:
            self.on_notify("Discord Compress", f"Encoding {clip.name} (<{int(target_mb + 1)}MB)...", progress=0.35)

        last_pct = [-1]

        def on_prog(frac: float) -> None:
            pct = int(frac * 100)
            if pct == last_pct[0]:
                return
            last_pct[0] = pct

            def ui() -> None:
                self._status_lbl.configure(
                    text=f"Compressing for Discord… {pct}%", text_color="#818CF8"
                )
                if self.on_notify and pct % 10 == 0:
                    self.on_notify("Discord Compress", f"{clip.name} — {pct}%", progress=frac)

            self._post_ui(ui)

        def worker() -> None:
            ok, msg = compress_for_discord(
                clip.path,
                out,
                self._duration or clip.duration_sec,
                target_mb=target_mb,
                track_gains=gains,
                track_regions=regions,
                on_progress=on_prog,
            )
            def done() -> None:
                if ok and out.is_file():
                    copy_file_to_clipboard(out)
                    self._status_lbl.configure(
                        text=f"Discord MP4 copied with edited audio ({format_size(out.stat().st_size)}) ✓", text_color="#76B900"
                    )
                    if self.on_notify:
                        self.on_notify("Discord Ready ✓", f"Press Ctrl+V to send ({format_size(out.stat().st_size)})", progress=1.0)
                else:
                    self._status_lbl.configure(text=f"Discord error: {msg[:30]}", text_color="#EF4444")
            self._post_ui(done)

        threading.Thread(target=worker, daemon=True).start()

    def toggle_pip(self) -> None:
        self.set_pip(not self._is_pip)

    def set_pip(self, enabled: bool) -> None:
        if self._is_pip == enabled:
            return
        self._is_pip = enabled
        self._pip_btn.configure(
            text="↙ Restore" if enabled else "🗗 PiP",
            fg_color="#2C4212" if enabled else "#2A2A2E",
            text_color="#A3E635" if enabled else "#F5F5F7",
        )
        if enabled:
            self._close_tracks_popover()
        self._apply_layout()
        if self.on_pip_change:
            self.on_pip_change(enabled)
        self.sync_resize_now()

    def floating_window_hwnds(self) -> list[int]:
        """Native handles of the Audio card / Studio, so a click inside them is not 'outside SMC'."""
        import ctypes

        out: list[int] = []
        for w in (self._tracks_popover, self._audio_studio_win):
            try:
                if w is not None and w.winfo_exists():
                    h = ctypes.windll.user32.GetAncestor(w.winfo_id(), 2)  # GA_ROOT
                    if h:
                        out.append(int(h))
            except Exception:
                pass
        return out

    def close_floating_windows(self) -> None:
        """Destroy every borderless child window (Audio card, Studio, scrub preview).

        They are topmost, so they would otherwise stay on the desktop after the
        overlay slides away or SMC quits.
        """
        self._close_tracks_popover()
        self._hide_scrub_preview()
        win = self._audio_studio_win
        if win is not None:
            try:
                if win.winfo_exists():
                    win.destroy()
            except Exception:
                pass
            self._audio_studio_win = None

    def shutdown(self) -> None:
        self.close_floating_windows()
        self._stop_worker.set()
        self.live_mixer.stop()
        self._release_capture_safely(async_kill=True)

    def _handle_back(self) -> None:
        self._close_tracks_popover()
        if self._audio_studio_win is not None and self._audio_studio_win.winfo_exists():
            try:
                self._audio_studio_win.destroy()
            except Exception:
                pass
            self._audio_studio_win = None
        if self._is_pip:
            self.set_pip(False)
        if self._is_fullscreen:
            self.set_fullscreen(False)
        self._hide_scrub_preview()
        self.stop_playback(hide_video=True, release_file=True)
        self.on_back()

    def _open_external_mpc(self) -> None:
        if not self._clip:
            return
        if self._is_fullscreen:
            self.set_fullscreen(False)
        self.stop_playback()
        launch_in_mpc(self._clip.path, self.cfg.mpc_path, self.cfg.mpc_fullscreen)

    def _toggle_play(self) -> None:
        if not self._clip:
            return
        self.resume_video_visibility()
        if self._playing:
            self._queue_cmd(CMD_PAUSE)
            self.live_mixer.stop()
            self._playing = False
            self._play_btn.configure(text="▶")
            self._vid_play_btn.configure(text="▶")
        else:
            self._queue_cmd(CMD_PLAY)
            self._playing = True
            self._play_btn.configure(text="⏸")
            self._vid_play_btn.configure(text="⏸")
            if self._live_mix_mode and self._track_controls:
                self._sync_live_mixer_gains()
                self.live_mixer.start(self._clip.path, len(self._track_controls), start_sec=self._current_sec)

    def seek_relative(self, delta_sec: float) -> None:
        if not self._clip:
            return
        self.resume_video_visibility()
        target = max(0.0, min(self._duration, self._current_sec + delta_sec))
        self._current_sec = target
        self._queue_cmd(CMD_SETPOSITION, f"{target:.3f}")
        self._update_pos_ui(target)
        if self._playing and self._live_mix_mode and self._track_controls:
            self.live_mixer.start(self._clip.path, len(self._track_controls), start_sec=target)

    def _on_timeline_scrub(self, sec: float) -> None:
        """Dragging the bar: follow the finger frame by frame, sound resumes on release."""
        self._scrubbing = True
        self._current_sec = max(0.0, min(self._duration, sec))
        self._update_pos_ui(self._current_sec)
        if self.live_mixer.is_running:
            self.live_mixer.stop()
        self._scrub_target = self._current_sec
        if self._scrub_job is None:
            self._scrub_job = self.after(28, self._flush_scrub)

    def _flush_scrub(self) -> None:
        self._scrub_job = None
        t = self._scrub_target
        if t is None:
            return
        if self._scrubbing:
            self._queue_cmd(CMD_SETPOSITION, f"{t:.3f}")
            self._scrub_sent = t
            self._scrub_job = self.after(45, self._flush_scrub_tail)

    def _flush_scrub_tail(self) -> None:
        self._scrub_job = None
        if self._scrubbing and self._scrub_target is not None and self._scrub_target != self._scrub_sent:
            self._flush_scrub()

    def _on_timeline_scrub_end(self) -> None:
        self._scrubbing = False
        if self._scrub_target is not None:
            self._queue_cmd(CMD_SETPOSITION, f"{self._scrub_target:.3f}")
            self._scrub_target = None
        self.after(120, self._ensure_live_audio)

    def _on_timeline_seek(self, sec: float) -> None:
        self._current_sec = max(0.0, min(self._duration, sec))
        self._queue_cmd(CMD_SETPOSITION, f"{self._current_sec:.3f}")
        self._update_pos_ui(self._current_sec)
        if self._playing and self._live_mix_mode and self._track_controls:
            self.live_mixer.start(self._clip.path, len(self._track_controls), start_sec=self._current_sec)

    def _apply_mpc_volume_async(self) -> None:
        if self._mpc_proc and self._mpc_proc.poll() is None:
            pid = self._mpc_proc.pid
            # Mute MPC-HC whenever LiveAudioMixer is driving multi-track audio!
            if self._live_mix_mode:
                vol, muted = 0.0, True
            else:
                vol, muted = self._volume_pct, not self._audio_enabled
            threading.Thread(
                target=_set_pid_audio_volume,
                args=(pid, vol, muted),
                daemon=True,
            ).start()
        if self._live_mix_mode:
            self.live_mixer.set_master(self._volume_pct / 100.0, not self._audio_enabled)

    def _on_volume_change(self, val: float) -> None:
        self._volume_pct = float(val)
        self._vol_lbl.configure(text=f"{int(round(self._volume_pct))}%")
        self._audio_btn.configure(
            text="🔇" if (not self._audio_enabled or self._volume_pct <= 0.5) else "🔊"
        )
        self._apply_mpc_volume_async()

    def _toggle_audio(self) -> None:
        self._audio_enabled = not self._audio_enabled
        self._audio_btn.configure(text="🔊" if self._audio_enabled else "🔇")
        self._apply_mpc_volume_async()

    # ------------------------------------------------------------------ Keyboard & Fullscreen
    def handle_key(self, keysym: str) -> bool:
        k = keysym.lower()
        if k == "left":
            self.seek_relative(-5.0)
            return True
        if k == "right":
            self.seek_relative(5.0)
            return True
        if k == "space":
            self._toggle_play()
            return True
        if k == "i":
            self._mark_start()
            return True
        if k == "o":
            self._mark_end()
            return True
        if k == "n":
            self._add_cut_segment()
            return True
        if k == "m":
            self._add_current_marker()
            return True
        if k == "f":
            self.toggle_fullscreen()
            return True
        if k == "h" and self._is_fullscreen:
            self._cinema = not self._cinema  # cinema: tools fade away when the mouse rests
            self._set_fs_controls_hidden(False)
            self._flash("Cinema mode ON — tools hide when idle (H to turn off)" if self._cinema else "Cinema mode off")
            self._bump_fs_controls()
            return True
        if k == "bracketleft":
            self._step_frame(-1)
            return True
        if k == "bracketright":
            self._step_frame(1)
            return True
        if k == "prior":
            self._navigate_adjacent(-1)
            return True
        if k == "next":
            self._navigate_adjacent(1)
            return True
        if k == "escape" and self._is_pip:
            self.set_pip(False)
            return True
        if k == "escape" and self._is_fullscreen:
            self.set_fullscreen(False)
            return True
        return False

    def toggle_fullscreen(self) -> None:
        self.set_fullscreen(not self._is_fullscreen)

    def sync_resize_now(self) -> None:
        """Queue a single non-blocking MPC-HC resize to match updated _video_host bounds."""
        self._resize_debounce_id = None
        if not self._mpc_hwnd:
            return
        try:
            host_hwnd = self._video_host.winfo_id()
            self._cmd_queue.put(("resize", host_hwnd))
        except Exception:
            pass

    def _bump_fs_controls(self) -> None:
        """Auto-reveal immersive controls on mouse movement and re-arm 3.2s idle hide in fullscreen."""
        if self._hud_hide_job is not None:
            try:
                self.after_cancel(self._hud_hide_job)
            except Exception:
                pass
            self._hud_hide_job = None
        if self._fs_controls_hidden:
            self._set_fs_controls_hidden(False)
        if self._is_fullscreen and self._playing and not self._is_pip and self._cinema:
            self._hud_hide_job = self.after(3200, self._on_fs_idle_timeout)

    def _on_fs_idle_timeout(self) -> None:
        self._hud_hide_job = None
        if self._is_fullscreen and self._playing and not self._is_pip:
            self._set_fs_controls_hidden(True)

    def _set_fs_controls_hidden(self, hidden: bool) -> None:
        if self._fs_controls_hidden == hidden:
            return
        self._fs_controls_hidden = hidden
        if hidden:
            self._close_tracks_popover()
        self._apply_layout()

    def set_fullscreen(self, enabled: bool) -> None:
        if self._is_fullscreen == enabled:
            return
        self._is_fullscreen = enabled
        self._fs_btn.configure(text="✕ Exit" if enabled else "⛶ Full")
        if not enabled:
            self._set_fs_controls_hidden(False)
            if self._hud_hide_job is not None:
                try:
                    self.after_cancel(self._hud_hide_job)
                except Exception:
                    pass
                self._hud_hide_job = None
        else:
            self._bump_fs_controls()
        self._apply_layout()
        # Never disable Back button — clicking Back in fullscreen cleanly exits fullscreen & goes back!
        if self.on_fullscreen_change:
            self.on_fullscreen_change(enabled)
        if self._resize_debounce_id is not None:
            try:
                self.after_cancel(self._resize_debounce_id)
            except Exception:
                pass
        # Perform ONE final resize after Tk settles the container/host geometry
        self._resize_debounce_id = self.after(15, self.sync_resize_now)

    # ------------------------------------------------------------------ LosslessCut-Style Multi-Cut & Trim
    # -- cut model: committed segments (non-overlapping, sorted) + one pending Start ------------
    def _flash(self, text: str, color: str = "") -> None:
        self._status_lbl.configure(text=text, text_color=color or self._pal["accent"])

    def _segment_index_at(self, sec: float) -> int | None:
        for i, (a, b) in enumerate(self._cut_segments):
            if a <= sec < b:
                return i
        return None

    def _cut_toggle(self) -> None:
        """One button: first click opens a cut, second click closes it."""
        if self._open_start is None:
            self._mark_start()
        else:
            self._mark_end()

    def _sync_cut_btn(self) -> None:
        btn = getattr(self, "_cut_btn", None)
        if btn is None:
            return
        pal = self._pal
        try:
            if self._open_start is not None:
                btn.configure(
                    text="\u2702  End cut",
                    fg_color=pal["accent"], hover_color=pal["accent_hover"], text_color=pal["accent_text"],
                )
            else:
                btn.configure(
                    text="\u2702  Start cut",
                    fg_color=pal["accent_soft"], hover_color=pal["bg_hover"], text_color=pal["accent"],
                )
        except Exception:
            pass

    def _mark_start(self) -> None:
        """Start: open a new segment at the playhead, or move the start of the segment it is inside."""
        if not self._clip:
            return
        t = round(float(self._current_sec), 2)
        i = self._segment_index_at(t)
        if i is not None:
            a, b = self._cut_segments[i]
            if b - t < 0.25:
                self._flash("Start is too close to the end of cut #%d" % (i + 1), "#EF4444")
                return
            self._cut_segments[i] = (t, b)
            self._sel_seg = i
            self._open_start = None
            self._flash(f"Cut #{i + 1} now starts at {format_duration(t)}", "#FDE68A")
        else:
            self._open_start = t
            self._sel_seg = None
            self._flash(f"Start {format_duration(t)}  \u2192  move on and click End cut", self._pal["accent"])
        self._refresh_cut_ui()

    def _mark_end(self) -> None:
        """End: close the pending segment at the playhead (or move the end of the segment it is in)."""
        if not self._clip:
            return
        t = round(float(self._current_sec), 2)
        if self._open_start is not None:
            s0 = self._open_start
            if t <= s0 + 0.2:
                self._flash("End must be after Start", "#EF4444")
                return
            for i, (a, b) in enumerate(self._cut_segments):
                if a < t and b > s0:
                    self._flash(f"That range overlaps cut #{i + 1}", "#EF4444")
                    return
            self._cut_segments.append((s0, t))
            self._cut_segments.sort(key=lambda seg: seg[0])
            self._sel_seg = self._cut_segments.index((s0, t))
            self._open_start = None
            self._flash(
                f"Cut #{self._sel_seg + 1}  {format_duration(s0)} \u2192 {format_duration(t)}", "#FDE68A"
            )
            self._refresh_cut_ui()
            return
        target = next((i for i, (a, b) in enumerate(self._cut_segments) if a < t <= b + 0.001), None)
        if target is None and self._sel_seg is not None and 0 <= self._sel_seg < len(self._cut_segments):
            if self._cut_segments[self._sel_seg][0] < t:
                target = self._sel_seg  # playhead is past the selected cut: extend its end
        for i, (a, b) in enumerate(self._cut_segments):
            if i == target:
                nxt = self._cut_segments[i + 1][0] if i + 1 < len(self._cut_segments) else self._duration
                if t - a < 0.25:
                    self._flash("End is too close to the start of that cut", "#EF4444")
                    return
                if t > nxt:
                    self._flash(f"That would overlap cut #{i + 2}", "#EF4444")
                    return
                self._cut_segments[i] = (a, t)
                self._sel_seg = i
                self._flash(f"Cut #{i + 1} now ends at {format_duration(t)}", "#FDE68A")
                self._refresh_cut_ui()
                return
        self._flash("Press Start first", "#EF4444")

    def _add_current_marker(self) -> None:
        if not self._clip:
            return
        self._markers = add_clip_marker(self._clip.path, self._current_sec)
        self._clip.markers = list(self._markers)
        self._timeline.set_markers(self._markers)
        self._render_cut_pills()
        self._status_lbl.configure(text=f"★ Marked @ {format_duration(self._current_sec)}", text_color="#FBBF24")

    def _remove_marker(self, sec: float) -> None:
        if not self._clip:
            return
        remaining = [m for m in getattr(self, "_markers", []) if abs(m - sec) > 0.2]
        self._markers = set_clip_markers(self._clip.path, remaining)
        self._clip.markers = list(self._markers)
        self._timeline.set_markers(self._markers)
        self._render_cut_pills()

    def _jump_to_marker(self, sec: float) -> None:
        target = max(0.0, sec - 1.5)
        self._timeline.set_current(target)
        self._on_timeline_seek(target)

    def _refresh_cut_ui(self) -> None:
        n = len(self._cut_segments)
        self._timeline.set_cut_state(self._cut_segments, self._sel_seg, self._open_start)
        self._sync_cut_btn()
        self._render_cut_pills()
        self._trim_btn.configure(text=f"Save cuts ({n})" if n else "Save cuts")

    def _on_segments_dragged(self, segments: list[tuple[float, float]]) -> None:
        self._cut_segments = list(segments)
        self._render_cut_pills()

    def _select_segment(self, idx: int) -> None:
        if 0 <= idx < len(self._cut_segments):
            self._sel_seg = idx
            self._render_cut_pills()

    def _render_cut_pills(self) -> None:
        """Segment list (and highlight markers) under the timeline."""
        for child in self._cuts_bar.winfo_children():
            child.destroy()
        n = len(self._cut_segments)
        markers = list(getattr(self, "_markers", []))
        if not n and not markers and self._open_start is None:
            self._cuts_bar.pack_forget()
            return
        self._cuts_bar.pack(fill="x", padx=10, pady=(0, 4))
        pal = self._pal

        if self._open_start is not None:
            ctk.CTkLabel(
                self._cuts_bar,
                text=f"Cut starts {format_duration(self._open_start)} \u2192 click End cut",
                font=("Segoe UI", 10, "bold"),
                text_color=pal["accent"],
            ).pack(side="left", padx=(0, 8))

        for idx, (s, e) in enumerate(self._cut_segments):
            selected = idx == self._sel_seg
            pill = ctk.CTkFrame(
                self._cuts_bar,
                fg_color="#4A3A12" if selected else "#33270E",
                border_width=2 if selected else 1,
                border_color="#FBBF24" if selected else "#8A5D0B",
                corner_radius=6,
            )
            pill.pack(side="left", padx=(0, 6), pady=2)
            ctk.CTkButton(
                pill,
                text=f"#{idx + 1}  {format_duration(s)} \u2192 {format_duration(e)}  ({format_duration(e - s)})",
                height=22,
                fg_color="transparent",
                hover_color="#4B3914",
                text_color="#FDE68A",
                font=("Segoe UI", 10, "bold"),
                command=lambda i=idx: self._pick_segment(i),
            ).pack(side="left", padx=(4, 0))
            ctk.CTkButton(
                pill,
                text="\u2715",
                width=22,
                height=22,
                fg_color="transparent",
                hover_color="#7F1D1D",
                text_color="#F87171",
                font=("Segoe UI", 10, "bold"),
                command=lambda i=idx: self._remove_cut_segment(i),
            ).pack(side="left", padx=(0, 2))

        for m_sec in markers:
            mpill = ctk.CTkFrame(self._cuts_bar, fg_color="#2E240B", border_width=1, border_color="#FBBF24", corner_radius=6)
            mpill.pack(side="left", padx=(0, 6), pady=2)
            ctk.CTkButton(
                mpill,
                text=f"\u2605 {format_duration(m_sec)}",
                height=22,
                width=68,
                fg_color="transparent",
                hover_color="#473711",
                text_color="#FBBF24",
                font=("Segoe UI", 10, "bold"),
                command=lambda ms=m_sec: self._jump_to_marker(ms),
            ).pack(side="left", padx=(4, 0))
            ctk.CTkButton(
                mpill,
                text="\u00d7",
                width=20,
                height=22,
                fg_color="transparent",
                hover_color="#7F1D1D",
                text_color="#FBBF24",
                font=("Segoe UI", 11, "bold"),
                command=lambda ms=m_sec: self._remove_marker(ms),
            ).pack(side="left", padx=(0, 2))

        if n >= 2:
            ctk.CTkButton(
                self._cuts_bar,
                text=f"Merge {n} cuts into one",
                height=24,
                fg_color=pal["bg_elevated"],
                hover_color=pal["bg_hover"],
                text_color=pal["text_primary"],
                font=("Segoe UI", 10, "bold"),
                command=self._do_merge,
            ).pack(side="right", padx=(6, 0), pady=2)

    def _pick_segment(self, idx: int) -> None:
        if 0 <= idx < len(self._cut_segments):
            self._sel_seg = idx
            s, _e = self._cut_segments[idx]
            self._timeline.set_cut_state(self._cut_segments, self._sel_seg, self._open_start)
            self._render_cut_pills()
            self._timeline.set_current(s)
            self._on_timeline_seek(s)

    def _jump_to_segment(self, seg_s: float, seg_e: float) -> None:
        self._timeline.set_current(seg_s)
        self._on_timeline_seek(seg_s)

    def _remove_cut_segment(self, idx: int) -> None:
        if 0 <= idx < len(self._cut_segments):
            self._cut_segments.pop(idx)
            self._sel_seg = None
            self._refresh_cut_ui()
            self._flash(f"Removed cut #{idx + 1}", "#A0A0A0")

    def _delete_segment(self) -> None:
        """Delete the selected cut, else the one under the playhead, else cancel a pending Start."""
        idx = self._sel_seg
        if idx is None or not (0 <= idx < len(self._cut_segments)):
            idx = self._segment_index_at(self._current_sec)
        if idx is not None:
            self._remove_cut_segment(idx)
            return
        if self._open_start is not None:
            self._open_start = None
            self._refresh_cut_ui()
            self._flash("Pending Start cancelled", "#A0A0A0")
            return
        self._flash("No cut selected", "#EF4444")

    def _add_cut_segment(self) -> None:
        """N key: same as End (kept so the old shortcut still works)."""
        self._mark_end()

    def _clear_cut_segments(self) -> None:
        self._cut_segments.clear()
        self._open_start = None
        self._sel_seg = None
        self._refresh_cut_ui()
        self._flash("Cuts cleared", "#A0A0A0")

    def _on_range_changed(self, start_sec: float, end_sec: float) -> None:
        # legacy drag handles of the single active range (hidden in the new flow)
        try:
            self._range_lbl.configure(text=f"{format_duration(start_sec)} \u2192 {format_duration(end_sec)}")
        except Exception:
            pass

    # ------------------------------------------------------------------ Saving
    def _segments_to_save(self) -> list[tuple[float, float]]:
        if self._cut_segments:
            return sorted(self._cut_segments, key=lambda seg: seg[0])
        s, e = self._timeline.get_range()
        if (s > 0.15 or e < self._duration - 0.15) and e - s >= 0.25:
            return [(s, e)]
        return []

    def _new_output_path(self, src: Path, tag: str) -> Path:
        out = src.with_name(f"{src.stem}_{tag}.mp4")
        if out.exists():
            out = src.with_name(f"{src.stem}_{tag}_{int(time.time())}.mp4")
        return out

    def _probe_new_clip(self, path: Path, game: str) -> ClipInfo | None:
        if not path.is_file():
            return None
        st = path.stat()
        info = probe_and_thumbnail(
            ClipInfo(path=path, name=path.stem, game=game, size_bytes=st.st_size, created_at=st.st_mtime)
        )
        save_meta_cache()
        return info

    def _do_trim(self) -> None:
        """Save cuts: one file per segment through trim_clip(). Never merges, never drops audio tracks."""
        if not self._clip:
            return
        segments = self._segments_to_save()
        if not segments:
            self._flash("Press Start, then End, to mark a cut", "#EF4444")
            return
        src = self._clip.path
        game_name = self._clip.game
        replace = bool(self._replace_var.get()) and len(segments) == 1
        note = ""
        if self._replace_var.get() and len(segments) > 1:
            note = " (Replace ignored: several cuts)"
        mp4_target = src.with_suffix(".mp4")
        outs = (
            [src.with_name(f"{src.stem}_tmp_trim.mp4")]
            if replace
            else [self._new_output_path(src, f"cut_{i}") for i in range(1, len(segments) + 1)]
        )

        self.stop_playback()
        self._trim_btn.configure(state="disabled", text="Saving...")
        self._flash(f"Saving {len(segments)} cut(s)...{note}", "#FBBF24")

        def worker() -> None:
            if replace:
                self._release_capture_safely(async_kill=False)
            saved: list[ClipInfo] = []
            failures: list[str] = []
            for i, ((s, e), out) in enumerate(zip(segments, outs), start=1):
                self._post_ui(lambda i=i: self._flash(f"Saving cut {i} of {len(segments)}...", "#FBBF24"))
                ok, msg = trim_clip(src, s, e, out, lossless=True)
                if ok and replace:
                    try:
                        src.unlink(missing_ok=True)
                        if mp4_target.exists() and mp4_target != src:
                            mp4_target.unlink(missing_ok=True)
                        out.rename(mp4_target)
                        msg = str(mp4_target)
                    except Exception as exc:
                        ok, msg = False, str(exc)
                if not ok:
                    failures.append(f"cut #{i}: {msg[:60]}")
                    continue
                info = self._probe_new_clip(Path(msg), game_name)
                if info is not None:
                    saved.append(info)
            self._post_ui(lambda: self._on_cuts_saved(saved, failures, replace))

        threading.Thread(target=worker, daemon=True).start()

    def _do_merge(self) -> None:
        """Merge cuts: explicit second action that joins every segment into ONE file."""
        if not self._clip or len(self._cut_segments) < 2:
            return
        segments = sorted(self._cut_segments, key=lambda seg: seg[0])
        src = self._clip.path
        game_name = self._clip.game
        out = self._new_output_path(src, "merged")
        self.stop_playback()
        self._trim_btn.configure(state="disabled", text="Merging...")
        self._flash(f"Merging {len(segments)} cuts...", "#FBBF24")

        def worker() -> None:
            ok, msg = trim_and_merge_segments(src, segments, out)
            saved: list[ClipInfo] = []
            failures: list[str] = []
            if ok:
                info = self._probe_new_clip(Path(msg), game_name)
                if info is not None:
                    saved.append(info)
            else:
                failures.append(msg[:80])
            self._post_ui(lambda: self._on_cuts_saved(saved, failures, False, merged=True))

        threading.Thread(target=worker, daemon=True).start()

    def _on_cuts_saved(
        self, saved: list[ClipInfo], failures: list[str], replaced: bool, merged: bool = False
    ) -> None:
        self._trim_btn.configure(state="normal")
        self._refresh_cut_ui()
        for info in saved:
            self.on_clip_updated(info)
        if replaced and saved:
            self.load_clip(saved[0], auto_play=False)
        if saved and self.on_notify:
            first = saved[0]
            if merged:
                title = "Cuts merged \u2713"
            elif len(saved) == 1:
                title = "Cut saved \u2713"
            else:
                title = f"{len(saved)} cuts saved \u2713"
            self.on_notify(
                title,
                first.name if len(saved) == 1 else f"{first.name} \u2026 {saved[-1].name}",
                action_text="Open clip \u2192",
                on_action=(lambda c=first: self.on_open_clip(c)) if self.on_open_clip else None,
            )
        if failures:
            self._flash("Failed: " + "; ".join(failures)[:90], "#EF4444")
        elif saved:
            self._flash("Saved \u2713", "#76B900")
