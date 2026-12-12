"""Embedded Portable Headless OBS Engine manager for zero-dependency capture & Instant Replay."""

from __future__ import annotations

import configparser
import ctypes
import ctypes.wintypes as wt
import json
import os
import secrets
import shutil
import subprocess
import threading
import time
import uuid
import warnings
from pathlib import Path

import psutil

from config import APP_DIR, BUNDLE_DIR

EMBEDDED_WS_PORT = 4456
EMBEDDED_PROFILE_NAME = "ClipVault"
EMBEDDED_SCENE_NAME = "ClipVault"

_SW_HIDE = 0
_SW_SHOW = 5
_GWL_EXSTYLE = -20
_WS_EX_APPWINDOW = 0x00040000
_WS_EX_TOOLWINDOW = 0x00000080


def get_engine_root() -> Path | None:
    """Locate the bundled _engine/obs directory (dev workspace or frozen release)."""
    for base in (APP_DIR, BUNDLE_DIR):
        cand = base / "_engine" / "obs"
        if (cand / "bin" / "64bit" / "obs64.exe").is_file():
            return cand
    return None


def get_engine_exe() -> Path | None:
    root = get_engine_root()
    if root is None:
        return None
    exe = root / "bin" / "64bit" / "obs64.exe"
    return exe if exe.is_file() else None


def get_engine_config_root() -> Path | None:
    root = get_engine_root()
    if root is None:
        return None
    return root / "config" / "obs-studio"


def get_engine_ws_password() -> str:
    """Password of the embedded OBS websocket ("" = not set yet). OBS listens on every network
    interface, so without one anybody on the same network could control the recorder."""
    cfg_root = get_engine_config_root()
    if cfg_root is None:
        return ""
    try:
        data = json.loads(
            (cfg_root / "plugin_config" / "obs-websocket" / "config.json").read_text(encoding="utf-8-sig"))
        return str(data.get("server_password") or "") if data.get("auth_required") else ""
    except Exception:
        return ""


def get_engine_profile_dir() -> Path | None:
    cfg_root = get_engine_config_root()
    if cfg_root is None:
        return None
    return cfg_root / "basic" / "profiles" / EMBEDDED_PROFILE_NAME


def _resolve_bundled_script(filename: str) -> str | None:
    engine_root = get_engine_root()
    candidates = []
    if engine_root is not None:
        candidates.append(engine_root / "scripts" / filename)
    candidates.extend([
        APP_DIR / filename,
        APP_DIR / "obs_scripts" / filename,
        BUNDLE_DIR / filename,
        BUNDLE_DIR / "obs_scripts" / filename,
    ])
    for p in candidates:
        if p.is_file():
            return str(p.resolve()).replace("\\", "/")
    return None


def _get_primary_screen_size() -> tuple[int, int]:
    try:
        u32 = ctypes.windll.user32
        w = int(u32.GetSystemMetrics(0) or 1920)
        h = int(u32.GetSystemMetrics(1) or 1080)
        if w >= 1280 and h >= 720:
            return w, h
    except Exception:
        pass
    return 1920, 1080


def _detect_primary_obs_monitor_id() -> str:
    """Return Windows DISPLAY# device interface ID for the primary monitor so OBS never starts on DUMMY."""
    try:
        class _DISPLAY_DEVICEW(ctypes.Structure):
            _fields_ = [
                ("cb", wt.DWORD),
                ("DeviceName", wt.WCHAR * 32),
                ("DeviceString", wt.WCHAR * 128),
                ("StateFlags", wt.DWORD),
                ("DeviceID", wt.WCHAR * 128),
                ("DeviceKey", wt.WCHAR * 128),
            ]

        u32 = ctypes.windll.user32
        first_attached = ""
        idx = 0
        while idx < 16:
            dd = _DISPLAY_DEVICEW()
            dd.cb = ctypes.sizeof(_DISPLAY_DEVICEW)
            if not u32.EnumDisplayDevicesW(None, idx, ctypes.byref(dd), 0):
                break
            if dd.StateFlags & 0x1:  # DISPLAY_DEVICE_ATTACHED_TO_DESKTOP
                mon = _DISPLAY_DEVICEW()
                mon.cb = ctypes.sizeof(_DISPLAY_DEVICEW)
                if u32.EnumDisplayDevicesW(dd.DeviceName, 0, ctypes.byref(mon), 1) and mon.DeviceID:
                    if dd.StateFlags & 0x4:  # DISPLAY_DEVICE_PRIMARY_DEVICE
                        return mon.DeviceID
                    if not first_attached:
                        first_attached = mon.DeviceID
            idx += 1
        return first_attached
    except Exception:
        return ""


def _detect_wasapi_4track_devices() -> dict[str, str]:
    """Detect separate Game/Chat/Media/Mic WASAPI endpoints (e.g. SteelSeries Sonar) when present."""
    found = {"game_id": "", "chat_id": "", "media_id": "", "mic_id": ""}
    try:
        from pycaw.pycaw import AudioUtilities

        with warnings.catch_warnings():
            warnings.simplefilter("ignore")
            devs = AudioUtilities.GetAllDevices()
        for d in devs:
            try:
                name = (d.FriendlyName or "").lower()
                did = str(d.id or "")
                state_val = int(getattr(d.state, "value", d.state) or 0)
                if state_val != 1 or not did:
                    continue
                if "sonar" in name and "gaming" in name and did.startswith("{0.0.0.") and not found["game_id"]:
                    found["game_id"] = did
                elif "sonar" in name and ("chat" in name or "discord" in name) and did.startswith("{0.0.0.") and not found["chat_id"]:
                    found["chat_id"] = did
                elif "sonar" in name and ("media" in name or "aux" in name) and did.startswith("{0.0.0.") and not found["media_id"]:
                    found["media_id"] = did
                elif "sonar" in name and "microphone" in name and did.startswith("{0.0.1.") and not found["mic_id"]:
                    found["mic_id"] = did
            except Exception:
                pass
    except Exception:
        pass
    return found


def _read_existing_external_obs_defaults() -> dict:
    """Safely inspect existing user OBS profile (if present) so ClipVault inherits replay time/path."""
    res = {"replay_sec": 120, "clips_dir": "", "cqp": 18, "encoder": "obs_nvenc_h264_tex"}
    appdata = os.environ.get("APPDATA", "")
    if not appdata:
        return res
    profiles_dir = Path(appdata) / "obs-studio" / "basic" / "profiles"
    if not profiles_dir.is_dir():
        return res

    active = None
    user_ini = Path(appdata) / "obs-studio" / "user.ini"
    if user_ini.is_file():
        try:
            for line in user_ini.read_text(encoding="utf-8-sig", errors="ignore").splitlines():
                if line.startswith("ProfileDir="):
                    active = line.split("=", 1)[1].strip()
                    break
        except Exception:
            pass

    ordered = [profiles_dir / active] if active and (profiles_dir / active).is_dir() else []
    ordered.extend(p for p in profiles_dir.iterdir() if p.is_dir() and p not in ordered)
    for prof in ordered:
        ini = prof / "basic.ini"
        if not ini.is_file():
            continue
        cp = configparser.ConfigParser(interpolation=None)
        cp.optionxform = str
        try:
            cp.read(ini, encoding="utf-8-sig")
            mode = cp.get("Output", "Mode", fallback="Advanced")
            sec = "AdvOut" if mode.lower().startswith("adv") else "SimpleOutput"
            res["replay_sec"] = max(15, min(1800, int(cp.get(sec, "RecRBTime", fallback="120"))))
            raw_dir = cp.get("AdvOut", "RecFilePath", fallback=cp.get("SimpleOutput", "FilePath", fallback="")).strip()
            if raw_dir:
                norm = str(Path(raw_dir.replace("\\\\", "\\")))
                if Path(norm).exists():
                    res["clips_dir"] = norm
            enc = cp.get("AdvOut", "RecEncoder", fallback="obs_nvenc_h264_tex")
            if enc:
                res["encoder"] = enc
            enc_json = prof / "recordEncoder.json"
            if enc_json.is_file():
                ed = json.loads(enc_json.read_text(encoding="utf-8"))
                res["cqp"] = int(ed.get("cqp", ed.get("crf", 18)))
            return res
        except Exception:
            pass
    return res


def _detect_nvidia_available() -> bool:
    try:
        import pynvml

        pynvml.nvmlInit()
        cnt = pynvml.nvmlDeviceGetCount()
        pynvml.nvmlShutdown()
        return cnt > 0
    except Exception:
        return False


def _hide_obs_windows_for_pid(pid: int) -> bool:
    """Hide top-level Qt windows belonging to the embedded OBS engine PID cleanly."""
    if not pid:
        return False
    u32 = ctypes.windll.user32
    found_any = False

    WNDENUMPROC = ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)

    def _cb(hwnd, _lparam):
        nonlocal found_any
        proc_id = wt.DWORD(0)
        u32.GetWindowThreadProcessId(hwnd, ctypes.byref(proc_id))
        if proc_id.value == pid:
            ex = u32.GetWindowLongW(hwnd, _GWL_EXSTYLE)
            new_ex = (ex | _WS_EX_TOOLWINDOW) & ~_WS_EX_APPWINDOW
            if new_ex != ex:
                u32.SetWindowLongW(hwnd, _GWL_EXSTYLE, new_ex)
            if u32.IsWindowVisible(hwnd):
                u32.ShowWindow(hwnd, _SW_HIDE)
            found_any = True
        return True

    cb = WNDENUMPROC(_cb)
    u32.EnumWindows(cb, 0)
    return found_any


def _show_obs_windows_for_pid(pid: int) -> None:
    if not pid:
        return
    u32 = ctypes.windll.user32
    WNDENUMPROC = ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)

    def _cb(hwnd, _lparam):
        proc_id = wt.DWORD(0)
        u32.GetWindowThreadProcessId(hwnd, ctypes.byref(proc_id))
        if proc_id.value == pid:
            length = u32.GetWindowTextLengthW(hwnd)
            if length > 0:
                ex = u32.GetWindowLongW(hwnd, _GWL_EXSTYLE)
                u32.SetWindowLongW(hwnd, _GWL_EXSTYLE, (ex & ~_WS_EX_TOOLWINDOW) | _WS_EX_APPWINDOW)
                u32.ShowWindow(hwnd, _SW_SHOW)
        return True

    cb = WNDENUMPROC(_cb)
    u32.EnumWindows(cb, 0)


class EmbeddedOBSEngine:
    """Manages the bundled headless OBS Studio portable engine inside _engine/obs/."""

    def __init__(self) -> None:
        self._proc: subprocess.Popen | None = None
        self._lock = threading.Lock()
        self._last_ws_port = EMBEDDED_WS_PORT

    @staticmethod
    def is_available() -> bool:
        return get_engine_exe() is not None

    def find_running_pids(self) -> list[int]:
        exe = get_engine_exe()
        if exe is None:
            return []
        try:
            target = str(exe.resolve()).lower()
        except Exception:
            target = str(exe).lower()
        pids: list[int] = []
        for proc in psutil.process_iter(["pid", "name", "exe"]):
            try:
                p_exe = proc.info.get("exe")
                if p_exe and str(Path(p_exe).resolve()).lower() == target:
                    pids.append(int(proc.info["pid"]))
            except Exception:
                pass
        return pids

    def is_running(self) -> bool:
        if self._proc is not None and self._proc.poll() is None:
            return True
        return bool(self.find_running_pids())

    def ensure_portable_config(
        self,
        clips_dir: str,
        ws_port: int = EMBEDDED_WS_PORT,
        reset_scenes: bool = False,
    ) -> tuple[bool, str]:
        engine_root = get_engine_root()
        cfg_root = get_engine_config_root()
        if engine_root is None or cfg_root is None:
            return False, "Bundled _engine/obs binaries not found."

        self._last_ws_port = int(ws_port or EMBEDDED_WS_PORT)
        # Ensure official OBS portable marker file exists
        portable_marker = engine_root / "portable_mode"
        if not portable_marker.exists():
            portable_marker.write_text("ClipVault Embedded Portable OBS Mode\n", encoding="utf-8")

        # Refresh bundled ClipVault bridge script inside _engine/obs/scripts (no legacy Smart_Replay_Mover)
        scripts_dir = engine_root / "scripts"
        scripts_dir.mkdir(parents=True, exist_ok=True)
        for fname, src in (
            ("obs_clipvault_bridge.lua", APP_DIR / "obs_scripts" / "obs_clipvault_bridge.lua"),
        ):
            if src.is_file():
                try:
                    shutil.copy2(src, scripts_dir / fname)
                except Exception:
                    pass

        prof_dir = cfg_root / "basic" / "profiles" / EMBEDDED_PROFILE_NAME
        scenes_dir = cfg_root / "basic" / "scenes"
        ws_dir = cfg_root / "plugin_config" / "obs-websocket"
        sentinel_dir = cfg_root / ".sentinel"
        for d in (prof_dir, scenes_dir, ws_dir, cfg_root / "scripts"):
            d.mkdir(parents=True, exist_ok=True)

        # Remove stale crash sentinels so Safe Mode popup NEVER interrupts background launch
        if sentinel_dir.is_dir():
            for sf in sentinel_dir.iterdir():
                try:
                    sf.unlink(missing_ok=True)
                except Exception:
                    pass

        # global.ini
        global_ini = cfg_root / "global.ini"
        if not global_ini.is_file():
            global_ini.write_text(
                "[General]\n"
                "FirstRun=true\n"
                "EnableAutoUpdates=false\n"
                "Language=en-US\n"
                "ConfirmOnExit=false\n",
                encoding="utf-8",
            )

        # user.ini (silent headless defaults — no tray icon, no shutdown confirmation, locked profile/scene)
        user_ini = cfg_root / "user.ini"
        user_cp = configparser.ConfigParser(interpolation=None)
        user_cp.optionxform = str
        if user_ini.is_file():
            try:
                user_cp.read(user_ini, encoding="utf-8-sig")
            except Exception:
                pass
        for sec, kv in {
            "General": {
                "FirstRun": "true",
                "ConfirmOnExit": "false",
                "HotkeyFocusType": "NeverDisableHotkeys",
                "WarnedAboutHideOBSFromCapture": "true",
            },
            "BasicWindow": {
                "PreviewEnabled": "false",
                "SysTrayEnabled": "false",
                "SysTrayWhenStarted": "false",
                "SysTrayMinimizeToTray": "false",
                "WarnBeforeStartingStream": "false",
                "WarnBeforeStoppingStream": "false",
                "WarnBeforeStoppingRecord": "false",
            },
            "Basic": {
                "Profile": EMBEDDED_PROFILE_NAME,
                "ProfileDir": EMBEDDED_PROFILE_NAME,
                "SceneCollection": EMBEDDED_SCENE_NAME,
                "SceneCollectionFile": f"{EMBEDDED_SCENE_NAME}.json",
                "ConfigOnNewProfile": "false",
            },
        }.items():
            if not user_cp.has_section(sec):
                user_cp.add_section(sec)
            for k, v in kv.items():
                user_cp.set(sec, k, v)
        with open(user_ini, "w", encoding="utf-8") as f:
            user_cp.write(f, space_around_delimiters=False)

        # obs-websocket config (dedicated port 4456, no popup alerts). The password is random per install and
        # kept, so an OBS that is already running still accepts us.
        ws_cfg = ws_dir / "config.json"
        ws_data = {
            "alerts_enabled": False,
            "auth_required": True,
            "first_load": False,
            "server_enabled": True,
            "server_password": get_engine_ws_password() or secrets.token_hex(16),
            "server_port": self._last_ws_port,
        }
        ws_cfg.write_text(json.dumps(ws_data, indent=4), encoding="utf-8")

        # Output folder normalization
        out_dir = clips_dir.strip() if clips_dir and Path(clips_dir).exists() else ""
        if not out_dir:
            out_dir = str(Path.home() / "Videos" / "ClipVault")
        Path(out_dir).mkdir(parents=True, exist_ok=True)
        out_dir_obs = str(Path(out_dir)).replace("\\", "/")

        primary_mon_id = _detect_primary_obs_monitor_id()
        # Profile basic.ini & recordEncoder.json
        basic_ini = prof_dir / "basic.ini"
        enc_json = prof_dir / "recordEncoder.json"
        schema_marker = cfg_root / ".clipvault_engine_v5"
        first_or_upgrade = reset_scenes or not basic_ini.is_file() or not (cfg_root / ".clipvault_engine_v3").is_file()
        sw, sh = _get_primary_screen_size()
        out_w, out_h = min(sw, 2560), min(sh, 1440)
        if not basic_ini.is_file():
            has_nv = _detect_nvidia_available()
            rec_enc = "obs_nvenc_h264_tex" if has_nv else "obs_x264"
            rb_sec = 60
            rb_mb = 512

            cp = configparser.ConfigParser(interpolation=None)
            cp.optionxform = str
            sections = {
                "General": {"Name": EMBEDDED_PROFILE_NAME},
                "Output": {
                    "Mode": "Advanced",
                    "FilenameFormatting": "%CCYY-%MM-%DD %hh-%mm-%ss",
                },
                "SimpleOutput": {
                    "FilePath": out_dir_obs,
                    "RecFormat2": "hybrid_mp4",
                    "RecRB": "true",
                    "RecRBTime": str(rb_sec),
                    "RecRBSize": str(rb_mb),
                    "RecRBPrefix": "Replay",
                    "RecEncoder": "nvenc" if "nvenc" in rec_enc else "x264",
                    "RecTracks": "15",
                },
                "AdvOut": {
                    "RecType": "Standard",
                    "RecFilePath": out_dir_obs,
                    "RecFormat2": "hybrid_mp4",
                    "RecTracks": "15",
                    "RecEncoder": rec_enc,
                    "RecAudioEncoder": "ffmpeg_aac",
                    "RecRB": "true",
                    "RecRBTime": str(rb_sec),
                    "RecRBSize": str(rb_mb),
                    "Track1Bitrate": "192",
                    "Track2Bitrate": "160",
                    "Track3Bitrate": "160",
                    "Track4Bitrate": "160",
                    "Track1Name": "Game",
                    "Track2Name": "Discord",
                    "Track3Name": "Mic",
                    "Track4Name": "Other Apps",
                },
                "Video": {
                    "BaseCX": str(sw),
                    "BaseCY": str(sh),
                    "OutputCX": str(out_w),
                    "OutputCY": str(out_h),
                    "FPSType": "0",
                    "FPSCommon": "60",
                    "ScaleType": "bicubic",
                    "ColorFormat": "NV12",
                    "ColorSpace": "709",
                    "ColorRange": "Partial",
                },
                "Audio": {
                    "SampleRate": "48000",
                    "ChannelSetup": "Stereo",
                },
            }
            for s, kv in sections.items():
                cp.add_section(s)
                for k, v in kv.items():
                    cp.set(s, k, v)
            with open(basic_ini, "w", encoding="utf-8") as f:
                cp.write(f, space_around_delimiters=False)

            enc_payload = (
                {"rate_control": "CBR", "bitrate": 10000, "preset2": "p5", "keyint_sec": 1}
                if "nvenc" in rec_enc
                else {"rate_control": "CBR", "bitrate": 8000, "preset": "veryfast", "keyint_sec": 1}
            )
            enc_json.write_text(json.dumps(enc_payload, indent=4), encoding="utf-8")
        else:
            cp = configparser.ConfigParser(interpolation=None)
            cp.optionxform = str
            try:
                cp.read(basic_ini, encoding="utf-8-sig")
                for sec, key in (("AdvOut", "RecFilePath"), ("SimpleOutput", "FilePath")):
                    if not cp.has_section(sec):
                        cp.add_section(sec)
                    cp.set(sec, key, out_dir_obs)
                if first_or_upgrade:
                    cp.set("AdvOut", "RecTracks", "15")
                    cp.set("SimpleOutput", "RecTracks", "15")
                    for tk_i, tk_name in ((1, "Game"), (2, "Discord"), (3, "Mic"), (4, "Other Apps")):
                        cp.set("AdvOut", f"Track{tk_i}Bitrate", "192" if tk_i == 1 else "160")
                        cp.set("AdvOut", f"Track{tk_i}Name", tk_name)
                with open(basic_ini, "w", encoding="utf-8") as f:
                    cp.write(f, space_around_delimiters=False)
            except Exception:
                pass

        # One-time quality migration: old installs used CQP (unlimited bitrate => 1.5 GB for 3 minutes).
        try:
            q_marker = cfg_root / ".smc_quality_v2"
            if not q_marker.is_file() and enc_json.is_file():
                data = json.loads(enc_json.read_text(encoding="utf-8"))
                if str(data.get("rate_control", "")).upper() in ("CQP", "CRF"):
                    data.pop("crf", None)
                    data.pop("cqp", None)
                    data["rate_control"] = "CBR"
                    data["bitrate"] = 10000 if "nvenc" in str(data.get("preset2", "p5")) or data.get("preset2") else 8000
                    data["keyint_sec"] = 1
                    enc_json.write_text(json.dumps(data, indent=4), encoding="utf-8")
                q_marker.write_text("2", encoding="utf-8")
        except Exception:
            pass

        # Scene collection ClipVault.json: 4 Zero-Echo Isolated Tracks + Centered Scale-Inner Display Capture
        scene_file = scenes_dir / f"{EMBEDDED_SCENE_NAME}.json"
        bridge_path = _resolve_bundled_script("obs_clipvault_bridge.lua")
        if first_or_upgrade or not scene_file.is_file():
            scripts_entries = []
            if bridge_path:
                scripts_entries.append({
                    "path": bridge_path,
                    "settings": {
                        "enable_bridge": True,
                        "ignore_obs_window": True,
                    },
                })

            devs = _detect_wasapi_4track_devices()
            has_split_sonar = bool(devs["game_id"] and devs["chat_id"])

            scene_uuid = str(uuid.uuid4())
            gc_uuid = str(uuid.uuid4())
            dc_uuid = str(uuid.uuid4())
            da_uuid = str(uuid.uuid4())
            disc_uuid = str(uuid.uuid4())
            other_uuid = str(uuid.uuid4())
            mic_uuid = str(uuid.uuid4())

            # Zero-Echo Strict 4-Track Isolation (NO duplicate PC-All mix!):
            #   Bit 0 (1) = Track 1: Game Audio ONLY
            #   Bit 1 (2) = Track 2: Discord Audio ONLY
            #   Bit 2 (4) = Track 3: Mic/Aux ONLY
            #   Bit 3 (8) = Track 4: Other PC Apps ONLY (Media/Browser — NO Game, NO Discord, NO Mic!)
            mic_dev = devs["mic_id"] or "default"
            if has_split_sonar:
                desktop_global = {
                    "prev_ver": 553648129,
                    "name": "Game Audio",
                    "uuid": da_uuid,
                    "id": "wasapi_output_capture",
                    "versioned_id": "wasapi_output_capture",
                    "settings": {"device_id": devs["game_id"]},
                    "mixers": 1,  # Track 1 ONLY
                    "volume": 1.0,
                    "enabled": True,
                    "muted": False,
                }
                discord_source = {
                    "prev_ver": 553648129,
                    "name": "Discord Audio",
                    "uuid": disc_uuid,
                    "id": "wasapi_output_capture",
                    "versioned_id": "wasapi_output_capture",
                    "settings": {"device_id": devs["chat_id"]},
                    "mixers": 2,  # Track 2 ONLY
                    "volume": 1.0,
                    "enabled": True,
                    "muted": False,
                }
                other_source = {
                    "prev_ver": 553648129,
                    "name": "Other Apps Audio",
                    "uuid": other_uuid,
                    "id": "wasapi_output_capture" if devs["media_id"] else "wasapi_process_output_capture",
                    "versioned_id": "wasapi_output_capture" if devs["media_id"] else "wasapi_process_output_capture",
                    "settings": (
                        {"device_id": devs["media_id"]}
                        if devs["media_id"]
                        else {"window": "Chrome:Chrome_WidgetWin_1:chrome.exe", "priority": 2}
                    ),
                    "mixers": 8,  # Track 4 ONLY
                    "volume": 1.0,
                    "enabled": True,
                    "muted": False,
                }
            else:
                # Non-Sonar PC: per-process audio isolation across all 4 tracks for ZERO overlap!
                desktop_global = {
                    "prev_ver": 553648129,
                    "name": "Game Audio",
                    "uuid": da_uuid,
                    "id": "wasapi_process_output_capture",
                    "versioned_id": "wasapi_process_output_capture",
                    "settings": {"window": "FiveM:grcWindow:FiveM_GTAProcess.exe", "priority": 2},
                    "mixers": 1,  # Track 1 ONLY
                    "volume": 1.0,
                    "enabled": True,
                    "muted": False,
                }
                discord_source = {
                    "prev_ver": 553648129,
                    "name": "Discord Audio",
                    "uuid": disc_uuid,
                    "id": "wasapi_process_output_capture",
                    "versioned_id": "wasapi_process_output_capture",
                    "settings": {"window": "Discord:Chrome_WidgetWin_1:Discord.exe", "priority": 2},
                    "mixers": 2,  # Track 2 ONLY
                    "volume": 1.0,
                    "enabled": True,
                    "muted": False,
                }
                other_source = {
                    "prev_ver": 553648129,
                    "name": "Other Apps Audio",
                    "uuid": other_uuid,
                    "id": "wasapi_process_output_capture",
                    "versioned_id": "wasapi_process_output_capture",
                    "settings": {"window": "Chrome:Chrome_WidgetWin_1:chrome.exe", "priority": 2},
                    "mixers": 8,  # Track 4 ONLY
                    "volume": 1.0,
                    "enabled": True,
                    "muted": False,
                }

            mic_global = {
                "prev_ver": 553648129,
                "name": "Mic/Aux",
                "uuid": mic_uuid,
                "id": "wasapi_input_capture",
                "versioned_id": "wasapi_input_capture",
                "settings": {"device_id": mic_dev},
                "mixers": 4,  # Track 3 ONLY
                "volume": 1.0,
                "enabled": True,
                "muted": False,
                "filters": [
                    {
                        "prev_ver": 553648129,
                        "name": "SMC RNNoise",
                        "id": "noise_suppress_filter_v2",
                        "versioned_id": "noise_suppress_filter_v2",
                        "settings": {"method": "rnnoise"},
                        "enabled": True,
                    }
                ],
            }

            scene_items = [
                {
                    "name": "Display Capture",
                    "source_uuid": dc_uuid,
                    "visible": False,
                    "locked": False,
                    "id": 1,
                    "pos": {"x": 0.0, "y": 0.0},
                    "scale": {"x": 1.0, "y": 1.0},
                    "align": 5,
                    "bounds_type": 2,  # OBS_BOUNDS_SCALE_INNER -> centers smaller monitor cleanly!
                    "bounds_align": 0,  # Center inside canvas bounds
                    "bounds": {"x": float(sw), "y": float(sh)},
                },
                {
                    "name": "Game Capture",
                    "source_uuid": gc_uuid,
                    "visible": True,
                    "locked": False,
                    "id": 2,
                    "pos": {"x": 0.0, "y": 0.0},
                    "scale": {"x": 1.0, "y": 1.0},
                    "align": 5,
                    "bounds_type": 2,
                    "bounds_align": 0,
                    "bounds": {"x": float(sw), "y": float(sh)},
                },
                {
                    "name": "Discord Audio",
                    "source_uuid": disc_uuid,
                    "visible": True,
                    "locked": False,
                    "id": 3,
                    "pos": {"x": 0.0, "y": 0.0},
                    "scale": {"x": 1.0, "y": 1.0},
                },
                {
                    "name": "Other Apps Audio",
                    "source_uuid": other_uuid,
                    "visible": True,
                    "locked": False,
                    "id": 4,
                    "pos": {"x": 0.0, "y": 0.0},
                    "scale": {"x": 1.0, "y": 1.0},
                },
            ]
            sources_list = [
                discord_source,
                other_source,
                {
                    "prev_ver": 553648129,
                    "name": "Game Capture",
                    "uuid": gc_uuid,
                    "id": "game_capture",
                    "versioned_id": "game_capture",
                    "settings": {"capture_mode": "any_fullscreen", "capture_cursor": True},
                    "mixers": 0,
                    "volume": 1.0,
                    "enabled": True,
                },
                {
                    "prev_ver": 553648129,
                    "name": "Display Capture",
                    "uuid": dc_uuid,
                    "id": "monitor_capture",
                    "versioned_id": "monitor_capture",
                    "settings": ({"monitor_id": primary_mon_id} if primary_mon_id else {}),
                    "mixers": 0,
                    "volume": 1.0,
                    "enabled": True,
                },
            ]
            scene_doc = {
                "name": EMBEDDED_SCENE_NAME,
                "AuxAudioDevice1": mic_global,
                "sources": sources_list,
                "scene_order": [{"name": EMBEDDED_SCENE_NAME}],
                "current_scene": EMBEDDED_SCENE_NAME,
                "current_program_scene": EMBEDDED_SCENE_NAME,
                "current_transition": "Fade",
                "transition_duration": 300,
                "modules": {"scripts-tool": scripts_entries},
                "resolution": {"x": sw, "y": sh},
                "version": 2,
            }
            if desktop_global["id"] == "wasapi_output_capture":
                scene_doc["DesktopAudioDevice1"] = desktop_global
            else:
                sources_list.insert(0, desktop_global)
                scene_items.append({
                    "name": "Game Audio",
                    "source_uuid": da_uuid,
                    "visible": True,
                    "locked": False,
                    "id": 5,
                    "pos": {"x": 0.0, "y": 0.0},
                    "scale": {"x": 1.0, "y": 1.0},
                })
            sources_list.append({
                "prev_ver": 553648129,
                "name": EMBEDDED_SCENE_NAME,
                "uuid": scene_uuid,
                "id": "scene",
                "versioned_id": "scene",
                "settings": {"id_counter": 6, "items": scene_items},
                "mixers": 0,
                "volume": 1.0,
                "enabled": True,
            })
            try:
                from core import audio_engine as _ae

                if _ae.native_wanted():
                    _ctl = _ae.control_dir()
                    if _ctl is not None:
                        _ctl.mkdir(parents=True, exist_ok=True)
                        _ae.convert_scene_to_native(scene_doc, _ctl)
            except Exception:
                pass
            scene_file.write_text(json.dumps(scene_doc, indent=4), encoding="utf-8")
            (cfg_root / ".clipvault_engine_v3").write_text("v3-4track-isolated\n", encoding="utf-8")
            (cfg_root / ".clipvault_engine_v4").write_text("v4-clipvault-native-bridge\n", encoding="utf-8")
            schema_marker.write_text("v5-primary-monitor-bound\n", encoding="utf-8")
        elif scene_file.is_file():
            # Ensure legacy Smart_Replay_Mover.lua is removed AND Display Capture has a valid monitor_id
            try:
                doc = json.loads(scene_file.read_text(encoding="utf-8"))
                changed = False
                cur_scripts = doc.get("modules", {}).get("scripts-tool", [])
                cleaned = [
                    s for s in cur_scripts
                    if "smart_replay_mover" not in str(s.get("path", "")).lower()
                ]
                if len(cleaned) != len(cur_scripts):
                    changed = True
                if bridge_path and not any("obs_clipvault_bridge" in str(s.get("path", "")).lower() for s in cleaned):
                    cleaned.append({
                        "path": bridge_path,
                        "settings": {"enable_bridge": True, "ignore_obs_window": True},
                    })
                    changed = True
                if changed:
                    doc.setdefault("modules", {})["scripts-tool"] = cleaned
                try:
                    from core import audio_engine as _ae

                    if _ae.native_wanted():
                        _ctl = _ae.control_dir()
                        if _ctl is not None:
                            _ctl.mkdir(parents=True, exist_ok=True)
                            if _ae.convert_scene_to_native(doc, _ctl):
                                changed = True
                    elif _ae.scene_is_native(doc):
                        # plugin removed or audio_mode=legacy: never leave unknown sources in the scene
                        if _ae.revert_scene_to_legacy(doc):
                            changed = True
                except Exception:
                    pass
                if primary_mon_id:
                    for src in doc.get("sources", []):
                        if src.get("id") == "monitor_capture":
                            st = src.setdefault("settings", {})
                            cur_mid = str(st.get("monitor_id", "")).strip()
                            if not cur_mid or cur_mid == "DUMMY":
                                st["monitor_id"] = primary_mon_id
                                changed = True
                if changed:
                    scene_file.write_text(json.dumps(doc, indent=4), encoding="utf-8")
                if not schema_marker.is_file():
                    schema_marker.write_text("v5-primary-monitor-bound\n", encoding="utf-8")
            except Exception:
                pass

        return True, f"Embedded OBS engine configured (4 Isolated Tracks, {out_w}x{out_h} @ 60fps -> {out_dir})"

    def start(self, clips_dir: str, ws_port: int = EMBEDDED_WS_PORT) -> tuple[bool, str]:
        with self._lock:
            exe = get_engine_exe()
            if exe is None:
                return False, "Embedded OBS engine missing (_engine/obs)."
            if self.is_running():
                return True, "Embedded OBS engine already active."

            ok, msg = self.ensure_portable_config(clips_dir, ws_port=ws_port)
            if not ok:
                return False, msg

            si = subprocess.STARTUPINFO()
            si.dwFlags |= subprocess.STARTF_USESHOWWINDOW
            si.wShowWindow = _SW_HIDE

            cmd = [
                str(exe),
                "--portable",
                "--multi",
                "--minimize-to-tray",
                "--disable-missing-files-check",
                "--disable-updater",
                "--startreplaybuffer",
                "--profile",
                EMBEDDED_PROFILE_NAME,
                "--collection",
                EMBEDDED_SCENE_NAME,
            ]
            try:
                self._proc = subprocess.Popen(
                    cmd,
                    cwd=str(exe.parent),
                    startupinfo=si,
                    creationflags=subprocess.DETACHED_PROCESS | subprocess.CREATE_NEW_PROCESS_GROUP,
                )
            except Exception as exc:
                return False, f"Failed to start embedded OBS: {exc}"

            pid = self._proc.pid
            threading.Thread(
                target=self._suppress_initial_window,
                args=(pid,),
                daemon=True,
                name="OBS-HideWindow",
            ).start()
            return True, f"Started embedded OBS engine (PID {pid})"

    @staticmethod
    def _suppress_initial_window(pid: int) -> None:
        # Suppress any transient Qt window frame during the first ~4s of startup
        for _ in range(40):
            _hide_obs_windows_for_pid(pid)
            time.sleep(0.1)

    def reveal_window(self) -> None:
        pids = self.find_running_pids()
        if not pids and self._proc and self._proc.poll() is None:
            pids = [self._proc.pid]
        for pid in pids:
            _show_obs_windows_for_pid(pid)

    def stop(self, timeout_sec: float = 3.5) -> None:
        with self._lock:
            targets: list[psutil.Process] = []
            for pid in self.find_running_pids():
                try:
                    targets.append(psutil.Process(pid))
                except Exception:
                    pass
            if self._proc is not None and self._proc.poll() is None:
                try:
                    p = psutil.Process(self._proc.pid)
                    if all(x.pid != p.pid for x in targets):
                        targets.append(p)
                except Exception:
                    pass

            for p in targets:
                try:
                    p.terminate()
                except Exception:
                    pass

            deadline = time.perf_counter() + timeout_sec
            for p in targets:
                rem = max(0.05, deadline - time.perf_counter())
                try:
                    p.wait(timeout=rem)
                except Exception:
                    try:
                        p.kill()
                    except Exception:
                        pass
            self._proc = None

    def restart(self, clips_dir: str, ws_port: int = EMBEDDED_WS_PORT) -> tuple[bool, str]:
        self.stop()
        time.sleep(0.25)
        return self.start(clips_dir, ws_port=ws_port)
