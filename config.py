"""Configuration management and OBS profile auto-detection for ClipVault Overlay."""

from __future__ import annotations

import configparser
import json
import os
import sys
from dataclasses import asdict, dataclass, field
from pathlib import Path
from typing import Any

if getattr(sys, "frozen", False):
    APP_DIR = Path(sys.executable).resolve().parent
    BUNDLE_DIR = Path(getattr(sys, "_MEIPASS", APP_DIR))
else:
    APP_DIR = Path(__file__).resolve().parent
    BUNDLE_DIR = APP_DIR

APP_NAME = "SMC"
APP_FULL_NAME = "SMC - Super Mega Clip"
GITHUB_REPO = "Sww10/SMC-super-mega-clip"
DEFAULT_UPDATE_URL = f"https://raw.githubusercontent.com/{GITHUB_REPO}/main/version.json"
APP_VERSION = "2.1.7"

DATA_DIR = APP_DIR / "data"
CACHE_DIR = APP_DIR / ".cache"


def _ensure_writable_dir(p: Path) -> bool:
    try:
        p.mkdir(parents=True, exist_ok=True)
        probe = p / ".smc_write_test"
        probe.write_text("ok", encoding="utf-8")
        probe.unlink(missing_ok=True)
        return True
    except OSError:
        return False


if not _ensure_writable_dir(DATA_DIR):
    _fallback_base = Path(os.environ.get("LOCALAPPDATA") or str(Path.home())) / "SMC"
    DATA_DIR = _fallback_base / "data"
    CACHE_DIR = _fallback_base / ".cache"

THUMBS_DIR = CACHE_DIR / "thumbs"
SETTINGS_FILE = DATA_DIR / "settings.json"
STATS_FILE = DATA_DIR / "usage_stats.json"
EVENT_BRIDGE_FILE = Path(os.environ.get("TEMP", str(CACHE_DIR))) / "clipvault_events.jsonl"
VIDEOS_FOLDER_BLOCKED = False


def detect_embedded_mpc_path() -> str | None:
    """Locate bundled portable MPC-HC executable inside _engine/mpc."""
    for base in (APP_DIR, BUNDLE_DIR):
        p = base / "_engine" / "mpc" / "mpc-hc64.exe"
        if p.is_file():
            return str(p)
    return None


def detect_mpc_path() -> str:
    """Locate MPC-HC executable on Windows (prefers bundled portable engine first)."""
    emb = detect_embedded_mpc_path()
    if emb:
        return emb
    candidates = [
        r"C:\Program Files (x86)\K-Lite Codec Pack\MPC-HC64\mpc-hc64.exe",
        r"C:\Program Files\K-Lite Codec Pack\MPC-HC64\mpc-hc64.exe",
        r"C:\Program Files\MPC-HC\mpc-hc64.exe",
        r"C:\Program Files (x86)\MPC-HC\mpc-hc.exe",
    ]
    for path in candidates:
        if Path(path).is_file():
            return path
    return candidates[0]


def detect_embedded_obs_path() -> str | None:
    """Locate bundled portable OBS engine executable inside _engine/obs."""
    for base in (APP_DIR, BUNDLE_DIR):
        p = base / "_engine" / "obs" / "bin" / "64bit" / "obs64.exe"
        if p.is_file():
            return str(p)
    return None


def detect_obs_path() -> str:
    """Locate OBS Studio executable on Windows (prefers bundled engine, then system install)."""
    emb = detect_embedded_obs_path()
    if emb:
        return emb
    candidates = [
        r"C:\Program Files\obs-studio\bin\64bit\obs64.exe",
        r"C:\Program Files (x86)\obs-studio\bin\64bit\obs64.exe",
    ]
    for path in candidates:
        if Path(path).is_file():
            return path
    return candidates[0]


def _read_active_obs_profile() -> str | None:
    appdata = os.environ.get("APPDATA", "")
    user_ini = Path(appdata) / "obs-studio" / "user.ini"
    if user_ini.is_file():
        try:
            for line in user_ini.read_text(encoding="utf-8-sig", errors="ignore").splitlines():
                if line.startswith("ProfileDir="):
                    val = line.split("=", 1)[1].strip()
                    if val:
                        return val
        except Exception:
            pass
    return None


def detect_obs_clips_dir() -> str:
    """Detect the active OBS profile recording/replay folder, prioritizing AdvOut RecFilePath."""
    appdata = os.environ.get("APPDATA", "")
    profiles_dir = Path(appdata) / "obs-studio" / "basic" / "profiles"
    if profiles_dir.is_dir():
        active_name = _read_active_obs_profile()
        ordered: list[Path] = []
        if active_name and (profiles_dir / active_name).is_dir():
            ordered.append(profiles_dir / active_name)
        for p in profiles_dir.iterdir():
            if p.is_dir() and p not in ordered:
                ordered.append(p)

        for profile in ordered:
            ini_path = profile / "basic.ini"
            if not ini_path.is_file():
                continue
            parser = configparser.ConfigParser(interpolation=None)
            try:
                parser.read(ini_path, encoding="utf-8-sig")
                output_mode = parser.get("Output", "Mode", fallback="Simple").strip()
                sections = (
                    ("AdvOut", "SimpleOutput")
                    if output_mode.lower().startswith("adv")
                    else ("AdvOut", "SimpleOutput")
                )
                for section in sections:
                    if parser.has_section(section):
                        for key in ("RecFilePath", "FilePath"):
                            raw_val = parser.get(section, key, fallback="").strip()
                            if raw_val:
                                norm = str(Path(raw_val.replace("\\\\", "\\")))
                                if Path(norm).exists():
                                    return norm
            except Exception:
                pass

    videos_dir = Path.home() / "Videos"
    if videos_dir.exists():
        return str(videos_dir)
    return str(Path.home())


def detect_obs_websocket_defaults() -> tuple[int, str]:
    """Read OBS WebSocket port and password from OBS config if present."""
    appdata = os.environ.get("APPDATA", "")
    ws_cfg = Path(appdata) / "obs-studio" / "plugin_config" / "obs-websocket" / "config.json"
    if ws_cfg.is_file():
        try:
            data = json.loads(ws_cfg.read_text(encoding="utf-8"))
            port = int(data.get("server_port", 4455))
            auth_req = bool(data.get("auth_required", False))
            password = str(data.get("server_password", "")) if auth_req else ""
            return port, password
        except Exception:
            pass
    return 4455, ""


@dataclass
class AppConfig:
    clips_dir: str = ""
    mpc_path: str = ""
    obs_path: str = ""
    obs_mode: str = "embedded"  # Built-in portable OBS engine
    obs_embedded_ws_port: int = 4456
    obs_ws_host: str = "127.0.0.1"
    obs_ws_port: int = 4455
    obs_ws_password: str = ""
    setup_completed: bool = False
    capture_mode: str = "auto"  # "auto" (Game + Screen) | "screen" (Full Screen) | "game" (Game Only)
    quality_preset: str = "balanced"  # "low" | "balanced" | "high" | "ultra"
    replay_seconds: int = 60
    settings_version: int = 2
    # Up to 5 "save last N seconds" buttons. Each slot has its own hotkey.
    replay_slots: list[dict] = field(default_factory=lambda: [{"seconds": 60, "hotkey": "alt+s", "enabled": True}])
    # Microphone gate: "always" records the mic all the time, "ptt" records it only while the key is held.
    mic_mode: str = "always"
    hotkey_mic_ptt: str = ""
    hotkey_mic_mode: str = ""
    # Extra folders SMC scans for existing clips (read-only: files are never moved).
    library_folders: list[str] = field(default_factory=list)
    library_scan_on_start: bool = True
    open_files_with_smc: bool = False
    hotkey_overlay: str = "alt+z"
    hotkey_replay: str = "alt+s"
    hotkey_record: str = "alt+r"
    hotkey_replay_toggle: str = ""
    hotkey_marker: str = "alt+m"
    auto_sort_by_game: bool = True
    toast_notifications: bool = True
    quiet_sound: bool = False
    ui_sounds: bool = True  # Plays clip save chime only
    mpc_fullscreen: bool = False
    follow_mouse_monitor: bool = False
    track_pc_time: bool = True
    clips_import_mode: str = ""  # "" (ask once) | "auto_folder" | "manual_only"
    imported_clips: list[str] = field(default_factory=list)
    gdrive_folder_name: str = "SMC"
    gdrive_auto_upload: bool = False
    gdrive_delete_after_upload: bool = False
    gdrive_local_sync_dir: str = ""
    update_manifest_url: str = DEFAULT_UPDATE_URL
    run_on_startup: bool = False
    clips_per_page: int = 18
    favorites: list[str] = field(default_factory=list)
    auto_cleanup_gb: float = 0.0
    track_labels: dict[str, str] = field(
        default_factory=lambda: {"0": "Game", "1": "Discord", "2": "Mic", "3": "Other Apps"}
    )
    theme_id: str = "cyber_neon"
    mic_noise_suppression: bool = False
    # Native 4-track audio engine (OBS plugin). "auto" = use it when the plugin is installed.
    audio_mode: str = "auto"  # "auto" | "native" | "legacy"
    audio_mic_device: str = "default"  # "default" | "off" | WASAPI endpoint id
    audio_game_exe: str = ""  # manual game override, e.g. "FiveM_GTAProcess.exe" (empty = auto-detect)
    audio_exclude_exes: list[str] = field(default_factory=list)  # never put these apps in Track 4

    def ensure_defaults(self) -> None:
        global VIDEOS_FOLDER_BLOCKED
        cur_ok = bool(self.clips_dir) and _ensure_writable_dir(Path(self.clips_dir))
        if cur_ok:
            self.clips_dir = str(Path(self.clips_dir))
        else:
            candidates = [
                Path.home() / "Videos" / "SMC",
                Path(os.environ.get("LOCALAPPDATA") or str(APP_DIR)) / "SMC" / "Clips",
                APP_DIR / "Clips",
            ]
            chosen: Path | None = None
            for idx, cand in enumerate(candidates):
                if _ensure_writable_dir(cand):
                    chosen = cand
                    if idx > 0:
                        VIDEOS_FOLDER_BLOCKED = True
                    break
            self.clips_dir = str(chosen or (APP_DIR / "Clips"))
        if not (self.update_manifest_url or "").strip():
            self.update_manifest_url = DEFAULT_UPDATE_URL

        emb_mpc = detect_embedded_mpc_path()
        if emb_mpc:
            self.mpc_path = emb_mpc
        elif not self.mpc_path:
            self.mpc_path = detect_mpc_path()

        emb_obs = detect_embedded_obs_path()
        if emb_obs:
            self.obs_mode = "embedded"
            self.obs_path = emb_obs
        else:
            if self.obs_mode not in ("embedded", "external"):
                self.obs_mode = "external"
            if not self.obs_path:
                self.obs_path = detect_obs_path()
        if not self.obs_embedded_ws_port:
            self.obs_embedded_ws_port = 4456
        if not self.obs_ws_port:
            port, pwd = detect_obs_websocket_defaults()
            self.obs_ws_port = port
            if not self.obs_ws_password and pwd:
                self.obs_ws_password = pwd
        if self.capture_mode not in ("screen", "game", "auto"):
            self.capture_mode = "auto"
        if (self.track_labels.get("0") or "").strip().lower() in ("pc", "pc all"):
            self.track_labels = {"0": "Game", "1": "Discord", "2": "Mic", "3": "Other Apps"}


def load_config() -> AppConfig:
    """Load configuration from disk or initialize with auto-detected defaults."""
    DATA_DIR.mkdir(parents=True, exist_ok=True)
    THUMBS_DIR.mkdir(parents=True, exist_ok=True)

    cfg = AppConfig()
    if SETTINGS_FILE.is_file():
        try:
            raw: dict[str, Any] = json.loads(SETTINGS_FILE.read_text(encoding="utf-8"))
            for key, value in raw.items():
                if hasattr(cfg, key):
                    setattr(cfg, key, value)
        except Exception:
            pass
    else:
        port, pwd = detect_obs_websocket_defaults()
        cfg.obs_ws_port = port
        cfg.obs_ws_password = pwd

    # One-time migration to the v2 defaults (sane quality, no forced noise filter, replay slots).
    try:
        if SETTINGS_FILE.is_file():
            raw_ver = int(raw.get("settings_version", 0)) if isinstance(raw, dict) else 0
        else:
            raw_ver = 2
    except Exception:
        raw_ver = 0
    if raw_ver < 2:
        cfg.mic_noise_suppression = False
        cfg.quality_preset = "balanced"
        legacy_hk = (cfg.hotkey_replay or "alt+s").strip().lower()
        secs = int(cfg.replay_seconds or 60)
        cfg.replay_slots = [{"seconds": max(10, secs), "hotkey": legacy_hk, "enabled": True}]
        cfg.settings_version = 2
    cfg.replay_slots = normalize_replay_slots(cfg.replay_slots)
    if cfg.mic_mode not in ("always", "ptt"):
        cfg.mic_mode = "always"

    cfg.ensure_defaults()
    save_config(cfg)
    return cfg


def normalize_replay_slots(slots) -> list[dict]:
    """Clean user slots: 1-5 entries, seconds 5..3600, no duplicate hotkeys."""
    out: list[dict] = []
    seen: set[str] = set()
    for it in list(slots or [])[:5]:
        try:
            secs = int(it.get("seconds", 60))
        except Exception:
            continue
        hk = str(it.get("hotkey", "") or "").strip().lower()
        if hk and hk in seen:
            hk = ""
        if hk:
            seen.add(hk)
        out.append({
            "seconds": max(5, min(3600, secs)), "hotkey": hk, "enabled": bool(it.get("enabled", True)),
            "primary": bool(it.get("primary", False)),
        })
    if not out:
        out = [{"seconds": 60, "hotkey": "alt+s", "enabled": True, "primary": True}]
    # exactly one primary button, and it must be an enabled one (the first enabled one if none was chosen)
    enabled = [x for x in out if x["enabled"]] or out
    keep = next((x for x in enabled if x["primary"]), enabled[0])
    for x in out:
        x["primary"] = x is keep
    return out


def save_config(cfg: AppConfig) -> None:
    """Persist configuration to disk."""
    DATA_DIR.mkdir(parents=True, exist_ok=True)
    SETTINGS_FILE.write_text(
        json.dumps(asdict(cfg), indent=2, ensure_ascii=False),
        encoding="utf-8",
    )


_STARTUP_REG_PATH = r"Software\Microsoft\Windows\CurrentVersion\Run"
_STARTUP_VALUE_NAME = "SMCOverlay"
_LEGACY_STARTUP_VALUE_NAME = "ClipVaultOverlay"


def get_startup_command() -> str:
    """Build the command string registered in Windows Run startup."""
    if getattr(sys, "frozen", False):
        return f'"{Path(sys.executable).resolve()}" --minimized'
    pyw = Path(sys.executable).with_name("pythonw.exe")
    interp = pyw if pyw.is_file() else Path(sys.executable)
    return f'"{interp}" "{APP_DIR / "main.py"}" --minimized'


def is_windows_startup_enabled() -> bool:
    """Check whether ClipVault is currently registered to run on Windows startup."""
    try:
        import winreg

        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, _STARTUP_REG_PATH, 0, winreg.KEY_READ) as key:
            for val_name in (_STARTUP_VALUE_NAME, _LEGACY_STARTUP_VALUE_NAME):
                try:
                    val, _ = winreg.QueryValueEx(key, val_name)
                    if val:
                        return True
                except FileNotFoundError:
                    continue
            return False
    except Exception:
        return False


def set_windows_startup(enabled: bool) -> tuple[bool, str]:
    """Enable or disable automatic launch when Windows starts (HKCU\\...\\Run)."""
    try:
        import winreg

        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, _STARTUP_REG_PATH, 0, winreg.KEY_SET_VALUE) as key:
            try:
                winreg.DeleteValue(key, _LEGACY_STARTUP_VALUE_NAME)
            except FileNotFoundError:
                pass
            if enabled:
                cmd = get_startup_command()
                winreg.SetValueEx(key, _STARTUP_VALUE_NAME, 0, winreg.REG_SZ, cmd)
                return True, "Startup enabled (SMC will launch quietly in tray)"
            try:
                winreg.DeleteValue(key, _STARTUP_VALUE_NAME)
            except FileNotFoundError:
                pass
            return True, "Startup disabled"
    except Exception as exc:
        return False, f"Startup registry error: {exc}"
