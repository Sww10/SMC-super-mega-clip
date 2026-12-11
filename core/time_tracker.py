"""Lightweight PC, foreground app/game, and recording time tracker."""

from __future__ import annotations

import ctypes
import ctypes.wintypes
import json
import threading
import time
from datetime import date, timedelta
from typing import Callable

import psutil

from config import DATA_DIR, STATS_FILE
from core.game_detector import sample_foreground_game


class _LASTINPUTINFO(ctypes.Structure):
    _fields_ = [("cbSize", ctypes.wintypes.UINT), ("dwTime", ctypes.wintypes.DWORD)]


def _get_idle_seconds() -> float:
    try:
        lii = _LASTINPUTINFO()
        lii.cbSize = ctypes.sizeof(_LASTINPUTINFO)
        if ctypes.windll.user32.GetLastInputInfo(ctypes.byref(lii)):
            millis = ctypes.windll.kernel32.GetTickCount() - lii.dwTime
            return max(0.0, millis / 1000.0)
    except Exception:
        pass
    return 0.0


_PRODUCT_NAMES = {
    "discord": "Discord", "discordptb": "Discord", "discordcanary": "Discord",
    "chrome": "Google Chrome", "msedge": "Microsoft Edge", "firefox": "Firefox", "brave": "Brave",
    "robloxplayerbeta": "Roblox", "robloxplayerlauncher": "Roblox", "robloxstudiobeta": "Roblox Studio",
    "steam": "Steam", "steamwebhelper": "Steam", "epicgameslauncher": "Epic Games",
    "explorer": "File Explorer", "lockapp": "Lock screen", "searchhost": "Windows Search",
    "searchapp": "Windows Search", "startmenuexperiencehost": "Start menu", "shellexperiencehost": "Windows Shell",
    "applicationframehost": "Windows app", "textinputhost": "Windows Shell",
    "pythonw": "SMC", "python": "SMC", "smc": "SMC", "clipvault": "SMC",
    "code": "VS Code", "claude": "Claude", "obs64": "OBS", "parsecd": "Parsec", "parsec": "Parsec",
    "spotify": "Spotify", "vlc": "VLC", "mpc-hc64": "Media player", "notepad": "Notepad",
    "winword": "Word", "excel": "Excel", "powerpnt": "PowerPoint", "telegram": "Telegram",
    "whatsapp": "WhatsApp", "snippingtool": "Snipping Tool", "ultimatecrosshairpro": "Crosshair overlay", "wallpaper64": "Wallpaper Engine", "nvidia app": "NVIDIA App", "nvidia overlay": "NVIDIA App", "medal": "Medal", "cuphead": "Cuphead", "fivem": "FiveM",
    "gta5": "GTA V", "javaw": "Minecraft", "valorant-win64-shipping": "Valorant",
}
_TITLE_PREFIXES = {"antig": "Antigravity", "discord": "Discord", "chrome": "Google Chrome", "youtube": "YouTube"}
SYSTEM_APPS = {"Lock screen", "File Explorer", "Windows Search", "Start menu", "Windows Shell", "Windows app", "Desktop", "SMC"}


def friendly_app_name(label: str) -> str:
    """Turn 'Window title (proc)' or a raw process/title into one stable product name."""
    import re

    text = (label or "").strip()
    if not text:
        return "Desktop"
    m = re.match(r"^(.*)\s\(([^()]+)\)$", text)
    proc = (m.group(2) if m else "").strip().lower().replace(".exe", "")
    if proc in _PRODUCT_NAMES:
        return _PRODUCT_NAMES[proc]
    low = text.lower()
    if low in _PRODUCT_NAMES:
        return _PRODUCT_NAMES[low]
    title = m.group(1).strip() if m else text
    if " - " in title:
        tail = title.rsplit(" - ", 1)[1].strip()
        if len(tail) >= 4:
            for pre, nice in _TITLE_PREFIXES.items():
                if tail.lower().startswith(pre):
                    return nice
            return tail[:28]
    for pre, nice in _TITLE_PREFIXES.items():
        if low.startswith(pre):
            return nice
    if proc:
        return proc[:1].upper() + proc[1:]
    return title[:28]


def get_active_app_label() -> str:
    """Return a clean label for the currently focused application/game."""
    try:
        hwnd = ctypes.windll.user32.GetForegroundWindow()
        if not hwnd:
            return "Desktop"
        pid = ctypes.wintypes.DWORD()
        ctypes.windll.user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
        proc_name = ""
        if pid.value:
            try:
                proc_name = psutil.Process(pid.value).name()
            except Exception:
                proc_name = ""
        length = ctypes.windll.user32.GetWindowTextLengthW(hwnd)
        title = ""
        if length > 0:
            buf = ctypes.create_unicode_buffer(length + 1)
            ctypes.windll.user32.GetWindowTextW(hwnd, buf, length + 1)
            title = buf.value.strip()

        clean_proc = proc_name.replace(".exe", "") if proc_name else ""
        if clean_proc.lower() in _PRODUCT_NAMES:
            return _PRODUCT_NAMES[clean_proc.lower()]
        if title and clean_proc and clean_proc.lower() not in title.lower():
            return friendly_app_name(f"{title[:32].strip()} ({clean_proc})")
        return friendly_app_name(title[:40].strip() or clean_proc or "Desktop")
    except Exception:
        return "Desktop"


def format_hm(seconds: int) -> str:
    h, rem = divmod(max(0, int(seconds)), 3600)
    m, s = divmod(rem, 60)
    if h > 0:
        return f"{h}h {m}m"
    if m > 0:
        return f"{m}m {s}s"
    return f"{s}s"


class TimeTracker:
    """Tracks daily PC active time, per-app/game time, and recording stats."""

    def __init__(self, is_recording_fn: Callable[[], bool] | None = None) -> None:
        self._is_recording_fn = is_recording_fn
        self._lock = threading.Lock()
        self._stop_event = threading.Event()
        self._thread: threading.Thread | None = None
        self._stats: dict = self._load()
        self.enabled = True

    def _load(self) -> dict:
        DATA_DIR.mkdir(parents=True, exist_ok=True)
        if STATS_FILE.is_file():
            try:
                return json.loads(STATS_FILE.read_text(encoding="utf-8"))
            except Exception:
                pass
        return {}

    def save(self) -> None:
        with self._lock:
            DATA_DIR.mkdir(parents=True, exist_ok=True)
            STATS_FILE.write_text(
                json.dumps(self._stats, indent=2, ensure_ascii=False),
                encoding="utf-8",
            )

    def _ensure_today(self) -> dict:
        today = date.today().isoformat()
        if today not in self._stats:
            self._stats[today] = {
                "total_pc_seconds": 0,
                "recording_seconds": 0,
                "clips_saved": 0,
                "apps": {},
            }
        return self._stats[today]

    def record_clip_saved(self) -> None:
        with self._lock:
            day = self._ensure_today()
            day["clips_saved"] = int(day.get("clips_saved", 0)) + 1
        self.save()

    def get_today_summary(self) -> dict:
        with self._lock:
            day = self._ensure_today()
            apps = dict(day.get("apps", {}))
            top_apps = sorted(apps.items(), key=lambda kv: kv[1], reverse=True)[:10]
            return {
                "date": date.today().isoformat(),
                "total_pc_seconds": int(day.get("total_pc_seconds", 0)),
                "recording_seconds": int(day.get("recording_seconds", 0)),
                "clips_saved": int(day.get("clips_saved", 0)),
                "top_apps": top_apps,
            }

    def get_weekly_summary(self) -> dict:
        """Return 7-day Screen Time breakdown, yesterday comparison, and top weekly apps."""
        today = date.today()
        with self._lock:
            days: list[dict] = []
            weekly_apps: dict[str, int] = {}
            total_week_pc = 0
            total_week_clips = 0
            for offset in range(6, -1, -1):
                d = today - timedelta(days=offset)
                iso = d.isoformat()
                entry = self._stats.get(iso, {})
                sec = int(entry.get("total_pc_seconds", 0))
                rec = int(entry.get("recording_seconds", 0))
                clips = int(entry.get("clips_saved", 0))
                total_week_pc += sec
                total_week_clips += clips
                days.append(
                    {
                        "date": iso,
                        "label": "Today" if offset == 0 else d.strftime("%a"),
                        "pc_seconds": sec,
                        "rec_seconds": rec,
                        "clips": clips,
                    }
                )
                for app_name, app_sec in entry.get("apps", {}).items():
                    weekly_apps[app_name] = weekly_apps.get(app_name, 0) + int(app_sec)

            today_sec = days[-1]["pc_seconds"]
            yest_sec = days[-2]["pc_seconds"] if len(days) >= 2 else 0
            top_weekly_apps = sorted(weekly_apps.items(), key=lambda kv: kv[1], reverse=True)[:10]
            return {
                "days": days,
                "today_seconds": today_sec,
                "yesterday_seconds": yest_sec,
                "weekly_pc_seconds": total_week_pc,
                "weekly_clips": total_week_clips,
                "top_apps": top_weekly_apps,
            }

    def get_range_summary(self, days: int = 7) -> dict:
        """Per-day totals and merged per-app totals for the last N days (+ the N days before, for comparison)."""
        today = date.today()
        out_days: list[dict] = []
        apps: dict[str, int] = {}
        total_pc = total_rec = prev_pc = 0
        with self._lock:
            for offset in range(days - 1, -1, -1):
                d = today - timedelta(days=offset)
                e = self._stats.get(d.isoformat(), {})
                pc = int(e.get("total_pc_seconds", 0))
                rec = int(e.get("recording_seconds", 0))
                total_pc += pc
                total_rec += rec
                out_days.append(
                    {"date": d.isoformat(), "label": d.strftime("%a") if days <= 7 else str(d.day), "pc": pc, "rec": rec,
                     "today": offset == 0}
                )
                for raw, sec in e.get("apps", {}).items():
                    nm = friendly_app_name(raw)
                    apps[nm] = apps.get(nm, 0) + int(sec)
            for offset in range(days, days * 2):
                d = today - timedelta(days=offset)
                prev_pc += int(self._stats.get(d.isoformat(), {}).get("total_pc_seconds", 0))
        return {"days": out_days, "apps": apps, "total_pc": total_pc, "total_rec": total_rec, "prev_pc": prev_pc}

    def start(self) -> None:
        if self._thread and self._thread.is_alive():
            return
        self._stop_event.clear()
        self._thread = threading.Thread(target=self._loop, daemon=True, name="TimeTracker")
        self._thread.start()

    def stop(self) -> None:
        self._stop_event.set()
        self.save()

    def _loop(self) -> None:
        tick = 0
        interval = 5
        while not self._stop_event.is_set():
            time.sleep(interval)
            if self._stop_event.is_set():
                break
            try:
                sample_foreground_game()
            except Exception:
                pass
            if not self.enabled:
                continue

            idle = _get_idle_seconds()
            if idle < 300:  # Count active PC time if user was active in the last 5 minutes
                app_label = get_active_app_label()
                is_rec = self._is_recording_fn() if self._is_recording_fn else False
                with self._lock:
                    day = self._ensure_today()
                    day["total_pc_seconds"] = int(day.get("total_pc_seconds", 0)) + interval
                    if is_rec:
                        day["recording_seconds"] = int(day.get("recording_seconds", 0)) + interval
                    apps = day.setdefault("apps", {})
                    apps[app_label] = int(apps.get(app_label, 0)) + interval

            tick += 1
            if tick % 6 == 0:  # Persist every 30s
                self.save()
