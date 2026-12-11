"""SMC native 4-track audio engine: Python control layer.

The real-time work (WASAPI process loopback, mixing, timestamps) happens inside the OBS
plugin ``smc-audio-sources.dll`` (see native/plugin). This module only:

  * detects whether the plugin is installed in the embedded OBS engine,
  * converts the OBS scene collection to / from the native sources,
  * writes ``config.ini`` (game, mic, gains ...) that the plugin watches,
  * reads ``status.json`` (per-track health + levels) written by the plugin.

No audio ever passes through Python. If the plugin is missing, SMC keeps using the legacy
OBS "Application Audio Capture" sources, exactly as before.
"""

from __future__ import annotations

import json
import os
import threading
import time
from pathlib import Path

SOURCE_ID = "smc_audio_track"
PLUGIN_DLL = "smc-audio-sources.dll"

# OBS source name -> track number (names are kept so the existing mixer UI keeps working)
TRACK_SOURCES = {
    "Game Audio": 1,
    "Discord Audio": 2,
    "Mic/Aux": 3,
    "Other Apps Audio": 4,
}
TRACK_LABELS = {1: "Game", 2: "Discord", 3: "Mic", 4: "Other"}
LEGACY_SOURCE_ID = "wasapi_process_output_capture"
LEGACY_MIC_ID = "wasapi_input_capture"


# ----------------------------------------------------------------- locations
def _engine_root() -> Path | None:
    from core.obs_engine import get_engine_root  # lazy: obs_engine imports this module

    return get_engine_root()


def plugin_path() -> Path | None:
    root = _engine_root()
    if root is None:
        return None
    # OBS is launched without --only-bundled-plugins (with it OBS ignores the DLL entirely),
    # so the plugin must sit in <engine>/obs-plugins/64bit/.
    dest = root / "obs-plugins" / "64bit" / PLUGIN_DLL
    if dest.is_file():
        return dest
    return dest if _install_from_payload(dest) else None


_payload_tried = False


def _install_from_payload(dest: Path) -> bool:
    """In-app updates never touch _engine/, so the release also ships the DLL in
    <app>/native_payload/. If the engine lacks it (old install updated from the app), copy it in."""
    global _payload_tried
    if _payload_tried:
        return dest.is_file()
    _payload_tried = True
    try:
        from config import APP_DIR, BUNDLE_DIR

        for base in (APP_DIR, BUNDLE_DIR):
            src = base / "native_payload" / PLUGIN_DLL
            if src.is_file():
                import shutil

                dest.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(src, dest)
                return dest.is_file()
    except Exception:
        pass
    return False


def control_dir() -> Path | None:
    root = _engine_root()
    if root is None:
        return None
    return root / "config" / "obs-studio" / "smc_audio"


_mode_cache: tuple[float, str] | None = None


def audio_mode_setting() -> str:
    """'auto' (native if the plugin exists), 'native' (same) or 'legacy' (force old sources)."""
    global _mode_cache
    now = time.monotonic()
    if _mode_cache is not None and now - _mode_cache[0] < 5.0:
        return _mode_cache[1]
    mode = "auto"
    try:
        from config import load_config

        m = str(getattr(load_config(), "audio_mode", "auto") or "auto").lower()
        mode = m if m in ("auto", "native", "legacy") else "auto"
    except Exception:
        pass
    _mode_cache = (now, mode)
    return mode


def native_available() -> bool:
    return plugin_path() is not None


def native_wanted() -> bool:
    return native_available() and audio_mode_setting() != "legacy"


# ----------------------------------------------------------------- scene conversion
def _iter_audio_entries(doc: dict):
    for key in ("DesktopAudioDevice1", "DesktopAudioDevice2", "AuxAudioDevice1", "AuxAudioDevice2"):
        v = doc.get(key)
        if isinstance(v, dict):
            yield v
    for s in doc.get("sources", []) or []:
        if isinstance(s, dict):
            yield s


def convert_scene_to_native(doc: dict, ctl_dir: Path) -> bool:
    """Turn Game/Discord/Mic/Other audio sources of an OBS scene collection into
    ``smc_audio_track`` sources. Mixer bitmasks (1,2,4,8) and filters (RNNoise) are kept."""
    changed = False
    for src in _iter_audio_entries(doc):
        track = TRACK_SOURCES.get(str(src.get("name", "")))
        if not track:
            continue
        want = {"track": track, "control_dir": str(ctl_dir)}
        if src.get("id") != SOURCE_ID or src.get("settings") != want:
            src["id"] = SOURCE_ID
            src["versioned_id"] = SOURCE_ID
            src["settings"] = want
            src["mixers"] = 1 << (track - 1)
            changed = True
    return changed


def scene_is_native(doc: dict) -> bool:
    return any(s.get("id") == SOURCE_ID for s in _iter_audio_entries(doc))


def revert_scene_to_legacy(doc: dict) -> bool:
    """Used when the plugin DLL is missing/disabled so OBS does not hold unknown sources."""
    changed = False
    legacy_window = {
        1: "FiveM:grcWindow:FiveM_GTAProcess.exe",
        2: "Discord:Chrome_WidgetWin_1:Discord.exe",
        4: "Chrome:Chrome_WidgetWin_1:chrome.exe",
    }
    for src in _iter_audio_entries(doc):
        if src.get("id") != SOURCE_ID:
            continue
        track = int((src.get("settings") or {}).get("track", 0) or TRACK_SOURCES.get(str(src.get("name", "")), 0))
        if track == 3:
            src["id"] = src["versioned_id"] = LEGACY_MIC_ID
            src["settings"] = {"device_id": "default"}
        else:
            src["id"] = src["versioned_id"] = LEGACY_SOURCE_ID
            src["settings"] = {"window": legacy_window.get(track, legacy_window[4]), "priority": 2}
        changed = True
    return changed


# ----------------------------------------------------------------- control channel
# Audio routers / mixers re-play the mic (and everything else) through their own
# sessions; capturing them in "Other apps" duplicates other tracks. Never capture.
DEFAULT_EXCLUDE_EXES = [
    "steelseriessonar.exe", "steelseriesgg.exe", "steelseriesengine3core.exe",
    "steelseriesggclient.exe", "voicemeeter.exe", "voicemeeterpro.exe",
    "voicemeeter8x64.exe", "nahimic3.exe", "nahimicservice.exe",
    "audiodg.exe", "obs64.exe", "obs-browser-page.exe",
]


class NativeAudioController:
    """Writes config.ini for the plugin and reads its status.json. Thread-safe, throttled."""

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._last_cfg_text = ""
        self._last_sync = 0.0
        self.last_game_exe = ""

    # -- files
    def _dir(self) -> Path | None:
        d = control_dir()
        if d is not None:
            try:
                d.mkdir(parents=True, exist_ok=True)
            except Exception:
                return None
        return d

    def write_config(
        self,
        game_exe: str = "",
        game_pid: int = 0,
        mic_device: str = "default",
        gains: dict[int, float] | None = None,
        mutes: dict[int, bool] | None = None,
        exclude_exes: list[str] | None = None,
        discord_exes: list[str] | None = None,
        other_enabled: bool = True,
    ) -> bool:
        d = self._dir()
        if d is None:
            return False
        lines = [
            f"game_exe={Path(game_exe).name if game_exe else ''}",
            f"game_pid={int(game_pid or 0)}",
            f"smc_pid={os.getpid()}",
            f"mic={mic_device or 'default'}",
            f"other_enabled={1 if other_enabled else 0}",
        ]
        if exclude_exes:
            lines.append("exclude_exes=" + "|".join(x.strip().lower() for x in exclude_exes if x.strip()))
        if discord_exes:
            lines.append("discord_exes=" + "|".join(x.strip().lower() for x in discord_exes if x.strip()))
        for t in range(1, 5):
            lines.append(f"gain{t}={float((gains or {}).get(t, 1.0)):.3f}")
            lines.append(f"mute{t}={1 if (mutes or {}).get(t) else 0}")
        text = "\n".join(lines) + "\n"
        with self._lock:
            if text == self._last_cfg_text:
                return True
            try:
                tmp = d / "config.ini.tmp"
                tmp.write_text(text, encoding="utf-8")
                os.replace(tmp, d / "config.ini")
                self._last_cfg_text = text
                return True
            except Exception:
                return False

    def read_status(self, max_age_sec: float = 5.0) -> dict | None:
        d = control_dir()
        if d is None:
            return None
        p = d / "status.json"
        try:
            data = json.loads(p.read_text(encoding="utf-8"))
        except Exception:
            return None
        age = time.time() - p.stat().st_mtime
        data["stale"] = age > max_age_sec
        return data

    # -- one sync step (called from the OBS poll loop; cheap + throttled)
    def sync(self, force: bool = False) -> None:
        now = time.monotonic()
        if not force and now - self._last_sync < 2.0:
            return
        self._last_sync = now
        game_exe = ""
        mic = "default"
        try:
            from config import load_config

            cfg = load_config()
            mic = str(getattr(cfg, "audio_mic_device", "default") or "default")
            manual = str(getattr(cfg, "audio_game_exe", "") or "").strip()
            extra = list(getattr(cfg, "audio_exclude_exes", []) or [])
        except Exception:
            manual, extra = "", []
        extra = sorted({str(x).strip().lower() for x in (extra + DEFAULT_EXCLUDE_EXES) if str(x).strip()})
        if manual:
            game_exe = manual
        else:
            try:
                from core.game_detector import detect_active_game

                _name, spec = detect_active_game()
                game_exe = spec.rsplit(":", 1)[-1] if spec else ""
            except Exception:
                game_exe = ""
        if game_exe:
            self.last_game_exe = game_exe
        elif self.last_game_exe:
            game_exe = self.last_game_exe  # keep the last game while alt-tabbed to desktop
        self.write_config(game_exe=game_exe, mic_device=mic, exclude_exes=extra)


_controller: NativeAudioController | None = None


def get_controller() -> NativeAudioController:
    global _controller
    if _controller is None:
        _controller = NativeAudioController()
    return _controller


def health_summary() -> list[tuple[str, bool, str]]:
    """(label, ok, detail) rows for the health panel."""
    if not native_available():
        return [("Native 4-track audio engine", False, "plugin not installed - using legacy OBS capture")]
    st = get_controller().read_status()
    if not st or st.get("stale"):
        return [("Native 4-track audio engine", False, "plugin installed, waiting for OBS to start it")]
    rows: list[tuple[str, bool, str]] = []
    if not st.get("process_loopback", True):
        rows.append(("Process loopback", False, f"Windows build {st.get('os_build')} does not support it"))
    for t in st.get("tracks", []):
        state = str(t.get("state", "?"))
        ok = state in ("OK", "DISABLED")
        srcs = ", ".join(f"{s.get('label')}" for s in t.get("sources", [])) or "no source"
        rows.append((f"Track {t.get('track')} {t.get('name')}", ok, f"{state} - {srcs} - {t.get('level_db')} dB"))
    return rows
