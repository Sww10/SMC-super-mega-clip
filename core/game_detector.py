"""Smart native Windows & OBS game detector and clip name normalizer for ClipVault."""

from __future__ import annotations

import ctypes
import ctypes.wintypes as wt
import re
import threading
import time
from pathlib import Path

import psutil

IGNORED_EXES = {
    "obs64", "obs32", "obs", "python", "pythonw", "clipvault", "clipvault overlay", "smc", "smc - super mega clip",
    "mpc-hc64", "mpc-hc", "mpc-be64", "vlc", "potplayermini64", "mpv",
    "ffprobe", "ffmpeg",
    "explorer", "discord", "discordptb", "discordcanary", "vesktop",
    "chrome", "msedge", "firefox", "brave", "opera", "operagx", "vivaldi", "arc",
    "spotify", "steam", "steamwebhelper", "epicgameslauncher", "riotclientservices",
    "riotclientux", "ubisoftconnect", "upc", "eadesktop", "eaapp", "battlenet",
    "playnite", "galaxyclient",
    "shellexperiencehost", "searchhost", "applicationframehost", "startmenuexperiencehost",
    "textinputhost", "widgets", "runtimebroker", "dllhost",
    "nvidia overlay", "nvcontainer", "dwm", "taskmgr", "cmd", "powershell", "pwsh",
    "windowsterminal", "code", "conhost", "smartscreen", "lockapp", "svchost",
    # overlays / helper tools that sit on top of games (never the game itself)
    "ultimatecrosshairpro", "ultimatecrosshairoverlay", "wallpaper64", "wallpaper32",
    "steelseriessonar", "steelseriesgg", "steelseriesengine3core", "msiafterburner", "rtss",
    "overwolf", "overwolfbrowser", "medal", "nvidia share", "gamebar", "gamebarftserver",
}

KNOWN_GAMES: dict[str, str] = {
    "fivem": "FiveM",
    "gtaprocess": "FiveM",
    "gta5": "Grand Theft Auto V",
    "gta5_enhanced": "Grand Theft Auto V",
    "playgtav": "Grand Theft Auto V",
    "rdr2": "Red Dead Redemption 2",
    "valorant": "VALORANT",
    "valorant-win64-shipping": "VALORANT",
    "cs2": "Counter-Strike 2",
    "csgo": "Counter-Strike",
    "fortniteclient-win64-shipping": "Fortnite",
    "fortnite": "Fortnite",
    "r5apex": "Apex Legends",
    "r5apex_dx12": "Apex Legends",
    "overwatch": "Overwatch 2",
    "cod": "Call of Duty",
    "blackops6": "Call of Duty",
    "modernwarfare": "Call of Duty",
    "rocketleague": "Rocket League",
    "tslgame": "PUBG",
    "league of legends": "League of Legends",
    "javaw": "Minecraft",
    "minecraft.windows": "Minecraft",
    "minecraft": "Minecraft",
    "eldenring": "Elden Ring",
    "nightreign": "Elden Ring Nightreign",
    "rustclient": "Rust",
    "discovery": "THE FINALS",
    "marvel-win64-shipping": "Marvel Rivals",
    "pioneergame": "ARC Raiders",
    "escapefromtarkov": "Escape from Tarkov",
    "escapefromtarkov_be": "Escape from Tarkov",
    "helldivers2": "Helldivers 2",
    "bf2042": "Battlefield 2042",
    "bf1": "Battlefield 1",
    "bfv": "Battlefield V",
    "bf4": "Battlefield 4",
    "aces": "War Thunder",
    "robloxplayerbeta": "Roblox",
    "genshinimpact": "Genshin Impact",
    "starrail": "Honkai Star Rail",
    "client-win64-shipping": "Wuthering Waves",
    "zenlesszonezero": "Zenless Zone Zero",
    "dota2": "Dota 2",
    "deadlock": "Deadlock",
    "palworld-win64-shipping": "Palworld",
    "cyberpunk2077": "Cyberpunk 2077",
    "fc26": "EA SPORTS FC 26",
    "fc25": "EA SPORTS FC 25",
    "fc24": "EA SPORTS FC 24",
    "fifa23": "FIFA 23",
    "deadbydaylight-win64-shipping": "Dead by Daylight",
    "rainbowsix": "Rainbow Six Siege",
    "rainbowsix_vulkan": "Rainbow Six Siege",
    "rainbowsix_be": "Rainbow Six Siege",
    "destiny2": "Destiny 2",
    "warframe.x64": "Warframe",
    "bg3": "Baldur's Gate 3",
    "bg3_dx11": "Baldur's Gate 3",
    "bdo": "Black Desert",
    "blackdesert64": "Black Desert",
    "pathofexile": "Path of Exile",
    "pathofexilesteam": "Path of Exile",
    "pathofexile2": "Path of Exile 2",
    "deltaforceclient-win64-shipping": "Delta Force",
    "uagame": "Arena Breakout Infinite",
    "b1-win64-shipping": "Black Myth Wukong",
    "polaris-win64-shipping": "Tekken 8",
    "streetfighter6": "Street Fighter 6",
    "forzahorizon5": "Forza Horizon 5",
    "assettocorsa": "Assetto Corsa",
    "acs": "Assetto Corsa",
    "beamng.drive.x64": "BeamNG.drive",
    "phasmophobia": "Phasmophobia",
    "lethal company": "Lethal Company",
    "repo": "R.E.P.O.",
    "schedule i": "Schedule I",
    "sotgame": "Sea of Thieves",
    "dayz_x64": "DayZ",
    "arma3_x64": "Arma 3",
    "squadgame": "Squad",
    "terraria": "Terraria",
    "stardew valley": "Stardew Valley",
    "witcher3": "The Witcher 3",
    "hogwartslegacy": "Hogwarts Legacy",
    "haloinfinite": "Halo Infinite",
    "wow": "World of Warcraft",
    "ffxiv_dx11": "Final Fantasy XIV",
    "overcooked2": "Overcooked 2",
    "it takes two": "It Takes Two",
    "splitfiction": "Split Fiction",
    "fragpunk": "FragPunk",
    "spectre": "Spectre Divide",
    "strinova": "Strinova",
    "once_human": "Once Human",
}

_GAME_WINDOW_CLASSES = {
    "unrealwindow",
    "unitywndclass",
    "grcwindow",
    "valve001",
    "launchunrealuwindowsclient",
    "cryengine",
    "sdl_app",
    "glfw30",
    "riotwindowclass",
    "fivem",
}

_GARBAGE_RE = re.compile(
    r"(-win64-shipping|_win64_shipping|-win32-shipping|_b\d+_gtaprocess|_dx11|_dx12|_be|_vulkan|_x64|\(64-bit\)|\(32-bit\)|\.exe$)",
    re.IGNORECASE,
)

_RECENT_LOCK = threading.Lock()
_RECENT_GAME: tuple[str, str, float] = ("", "", 0.0)


def record_detected_game(game_name: str, window_spec: str = "") -> None:
    """Remember the latest real active game so Display Capture / Alt-Tab keeps accurate naming."""
    clean = (game_name or "").strip()
    if not clean or clean.lower() in ("desktop", "general", "other", "replay") or clean.lower() in IGNORED_EXES:
        return
    with _RECENT_LOCK:
        global _RECENT_GAME
        _RECENT_GAME = (clean, window_spec or _RECENT_GAME[1], time.monotonic())


def get_recent_detected_game(max_age_sec: float = 180.0) -> tuple[str, str]:
    with _RECENT_LOCK:
        name, spec, ts = _RECENT_GAME
    if name and (time.monotonic() - ts) <= max_age_sec:
        return name, spec
    return "", ""


def _clean_game_name_raw(raw_name: str, clip_filename: str = "", window_title: str = "") -> str:
    """Normalize an executable name, folder name, window title, or filename prefix into a clean game title."""
    cand = (raw_name or "").strip()
    low = cand.lower()

    if "fivem" in low or "gtaprocess" in low:
        return "FiveM"
    if low in KNOWN_GAMES:
        # Ignore random javaw unless window title clearly mentions Minecraft
        if low == "javaw" and window_title and "minecraft" not in window_title.lower():
            return "Desktop"
        return KNOWN_GAMES[low]

    stripped = _GARBAGE_RE.sub("", cand).strip(" -_")
    s_low = stripped.lower()
    if s_low in KNOWN_GAMES:
        return KNOWN_GAMES[s_low]

    for k, pretty in KNOWN_GAMES.items():
        if k in s_low and len(k) >= 4 and k != "javaw":
            return pretty

    bad_names = IGNORED_EXES | {"general", "desktop", "obs", "other", "replay", "clipvault", "smc", "imported", "clips"}
    if not stripped or s_low in bad_names:
        if clip_filename:
            stem = Path(clip_filename).stem
            m = re.split(r"\s*[-•]\s*Replay|\s*[-•]\s*\d{4}-\d{2}-\d{2}|\s+20\d{2}-\d{2}-\d{2}", stem, maxsplit=1)
            if m and m[0].strip() and m[0].strip().lower() != stem.lower():
                prefix = m[0].strip()
                if prefix.lower() not in bad_names:
                    rec = clean_game_name(prefix, "")
                    if rec != "Desktop":
                        return rec
        if window_title:
            wt_clean = re.sub(r"\s+", " ", window_title).strip()
            wt_low = wt_clean.lower()
            for k, pretty in KNOWN_GAMES.items():
                if len(k) >= 4 and k in wt_low:
                    return pretty
        return "Desktop"

    # If the window title is cleaner & readable than an ugly binary stem, prefer title's main segment
    if window_title and (stripped.lower() == s_low or "_" in stripped):
        wt_head = re.split(r"\s+[|\-–—]\s+", window_title.strip(), maxsplit=1)[0].strip()
        if 3 <= len(wt_head) <= 36 and wt_head.lower() not in bad_names:
            return wt_head

    return stripped[:40].strip()


# Everyday programs are not games: a clip of them is just "Desktop" (so the game list only shows games).
_NON_GAME_RE = re.compile(
    r"^(?:"
    r"claude|chatgpt|openai|gemini|copilot|chrome|chromium|firefox|msedge|microsoft edge|brave|opera|vivaldi|"
    r"discord|spotify|telegram|whatsapp|slack|teams|zoom|skype|outlook|thunderbird|"
    r"snippingtool|snipping tool|screenclip|sharex|lightshot|obs|obs64|obs studio|streamlabs|"
    r"nvidia|geforce|nvcontainer|shadowplay|radeon|eartrumpet|"
    r"explorer|file explorer|taskmgr|task manager|systemsettings|control panel|cmd|powershell|windowsterminal|"
    r"vscode|visual studio|devenv|pycharm|androidstudio|android studio|sublime|notepad|"
    r"python|pythonw|github|winword|excel|powerpoint|onenote|notion|obsidian|"
    r"photoshop|illustrator|premiere|aftereffects|davinci|figma|canva|mspaint|"
    r"vlc|mpc-hc|potplayer|netflix|youtube|tiktok|instagram|twitter|facebook|reddit|"
    r"anydesk|teamviewer|onedrive|dropbox|winrar|7zip|clipchamp|"
    r"steam|steamwebhelper|epicgameslauncher|epic games launcher|battle\.net|origin|ubisoft connect|gog galaxy|"
    r"smc|clipvault|super mega clip|desktop|general|other|replay|imported|clips"
    r")(?![a-z0-9])",
    re.IGNORECASE,
)


def is_non_game_name(name: str) -> bool:
    low = (name or "").strip().lower()
    if not low or low == "desktop":
        return True
    if low in {v.lower() for v in KNOWN_GAMES.values()}:
        return False
    return bool(_NON_GAME_RE.match(low))


def clean_game_name(raw_name: str, clip_filename: str = "", window_title: str = "") -> str:
    """Pretty game title, or "Desktop" for anything that is an everyday program rather than a game."""
    name = _clean_game_name_raw(raw_name, clip_filename, window_title)
    return "Desktop" if is_non_game_name(name) else name



def _proc_name_by_pid(pid: int) -> str:
    if not pid:
        return ""
    try:
        return psutil.Process(pid).name()
    except Exception:
        return ""


def _get_foreground_window_info() -> tuple[str, str, str]:
    """Return (exe_stem, window_title, window_class) for the foreground window."""
    try:
        u32 = ctypes.windll.user32
        hwnd = u32.GetForegroundWindow()
        if not hwnd:
            return "", "", ""
        pid = wt.DWORD(0)
        u32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
        t_buf = ctypes.create_unicode_buffer(256)
        c_buf = ctypes.create_unicode_buffer(128)
        u32.GetWindowTextW(hwnd, t_buf, 256)
        u32.GetClassNameW(hwnd, c_buf, 128)
        exe_name = _proc_name_by_pid(int(pid.value))
        stem = Path(exe_name).stem if exe_name else ""
        return stem, t_buf.value.strip(), c_buf.value.strip()
    except Exception:
        return "", "", ""


def _find_visible_game_window() -> tuple[str, str]:
    """Scan visible top-level windows (works great when user clicked ClipVault during fullscreen gaming)."""
    try:
        u32 = ctypes.windll.user32
        sw = max(1, int(u32.GetSystemMetrics(0) or 1920))
        sh = max(1, int(u32.GetSystemMetrics(1) or 1080))
        screen_area = sw * sh

        candidates: list[tuple[int, str, str]] = []
        WNDENUMPROC = ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)

        def _enum_cb(hwnd, _lparam):
            try:
                if not u32.IsWindowVisible(hwnd) or u32.IsIconic(hwnd):
                    return True
                t_len = u32.GetWindowTextLengthW(hwnd)
                if t_len <= 0:
                    return True
                rc = wt.RECT()
                if not u32.GetWindowRect(hwnd, ctypes.byref(rc)):
                    return True
                w = max(0, rc.right - rc.left)
                h = max(0, rc.bottom - rc.top)
                if w < 640 or h < 420:
                    return True
                pid = wt.DWORD(0)
                u32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
                exe_name = _proc_name_by_pid(int(pid.value))
                stem = Path(exe_name).stem if exe_name else ""
                low = stem.lower()
                if not stem or low in IGNORED_EXES:
                    return True

                t_buf = ctypes.create_unicode_buffer(256)
                c_buf = ctypes.create_unicode_buffer(128)
                u32.GetWindowTextW(hwnd, t_buf, 256)
                u32.GetClassNameW(hwnd, c_buf, 128)
                title = t_buf.value.strip()
                cls_name = c_buf.value.strip()
                cls_low = cls_name.lower()

                pretty = clean_game_name(stem, window_title=title)
                if pretty == "Desktop":
                    return True

                score = 0
                if "fivem" in low or "gtaprocess" in low or low in KNOWN_GAMES or _GARBAGE_RE.sub("", low) in KNOWN_GAMES:
                    score += 100
                if cls_low in _GAME_WINDOW_CLASSES:
                    score += 60
                if (w * h) >= screen_area * 0.85:
                    score += 40
                if score > 0:
                    spec = f"{title}:{cls_name}:{stem}.exe" if cls_name else f"{title}::{stem}.exe"
                    candidates.append((score, pretty, spec))
            except Exception:
                pass
            return True

        cb = WNDENUMPROC(_enum_cb)
        u32.EnumWindows(cb, 0)
        if candidates:
            candidates.sort(key=lambda x: x[0], reverse=True)
            _, best_name, best_spec = candidates[0]
            return best_name, best_spec
    except Exception:
        pass
    return "", ""


def _find_running_known_game() -> tuple[str, str]:
    """Scan active processes for a known game running even when Alt-Tabbed."""
    try:
        for proc in psutil.process_iter(["name", "pid"]):
            raw = proc.info.get("name") or ""
            stem = Path(raw).stem
            low = stem.lower()
            if not stem or low in IGNORED_EXES or low == "javaw":
                continue
            if "fivem" in low or "gtaprocess" in low:
                return "FiveM", f"{stem}:{raw}:{raw}"
            if low in KNOWN_GAMES:
                return KNOWN_GAMES[low], f"{stem}:{raw}:{raw}"
            cleaned = _GARBAGE_RE.sub("", low).strip(" -_")
            if cleaned in KNOWN_GAMES:
                return KNOWN_GAMES[cleaned], f"{stem}:{raw}:{raw}"
    except Exception:
        pass
    return "", ""


def sample_foreground_game() -> None:
    """Lightweight poll helper so recent active game stays known across Alt-Tabs or overlay opens."""
    fg_stem, fg_title, fg_cls = _get_foreground_window_info()
    if fg_stem and fg_stem.lower() not in IGNORED_EXES:
        pretty = clean_game_name(fg_stem, window_title=fg_title)
        if pretty != "Desktop":
            fg_cls_low = fg_cls.lower()
            # Only remember as a game if it's a known game, a game-engine class, or a large fullscreen-like window
            is_known = (
                "fivem" in fg_stem.lower()
                or fg_stem.lower() in KNOWN_GAMES
                or _GARBAGE_RE.sub("", fg_stem.lower()) in KNOWN_GAMES
                or fg_cls_low in _GAME_WINDOW_CLASSES
            )
            if is_known:
                spec = f"{fg_title}:{fg_cls}:{fg_stem}.exe" if fg_cls else f"{fg_title}::{fg_stem}.exe"
                record_detected_game(pretty, spec)
                return

    vis_name, vis_spec = _find_visible_game_window()
    if vis_name:
        record_detected_game(vis_name, vis_spec)


def detect_active_game(obs_hooked_exe: str = "", obs_hooked_title: str = "") -> tuple[str, str]:
    """Return (pretty_game_name, obs_wasapi_window_spec) using OBS hook + Foreground + Visible Game + Recent + Process scan."""
    # 1. OBS Game Capture hooked exe
    if obs_hooked_exe:
        stem = Path(obs_hooked_exe).stem
        if stem.lower() not in IGNORED_EXES:
            pretty = clean_game_name(stem, window_title=obs_hooked_title)
            if pretty != "Desktop":
                exe_full = obs_hooked_exe if obs_hooked_exe.lower().endswith(".exe") else f"{stem}.exe"
                spec = f"{obs_hooked_title or stem}::{exe_full}"
                record_detected_game(pretty, spec)
                return pretty, spec

    # 2. Foreground Window (if user is actively in a known/game-engine window — handles Fullscreen Display Capture!)
    fg_stem, fg_title, fg_cls = _get_foreground_window_info()
    if fg_stem and fg_stem.lower() not in IGNORED_EXES:
        pretty = clean_game_name(fg_stem, window_title=fg_title)
        low = fg_stem.lower()
        is_game = (
            "fivem" in low
            or low in KNOWN_GAMES
            or _GARBAGE_RE.sub("", low) in KNOWN_GAMES
            or fg_cls.lower() in _GAME_WINDOW_CLASSES
        )
        if pretty != "Desktop" and is_game:
            spec = f"{fg_title}:{fg_cls}:{fg_stem}.exe" if fg_cls else f"{fg_title}::{fg_stem}.exe"
            record_detected_game(pretty, spec)
            return pretty, spec

    # 3. Visible game window behind overlay (e.g. user opened ClipVault to hit Record/Stop/Save)
    vis_name, vis_spec = _find_visible_game_window()
    if vis_name:
        record_detected_game(vis_name, vis_spec)
        return vis_name, vis_spec

    # 4. Recently active game (Alt-Tab within last 3 minutes)
    rec_name, rec_spec = get_recent_detected_game(max_age_sec=180.0)
    if rec_name:
        return rec_name, rec_spec

    # 5. Background running known game process
    running_name, running_spec = _find_running_known_game()
    if running_name:
        record_detected_game(running_name, running_spec)
        return running_name, running_spec

    return "Desktop", ""
