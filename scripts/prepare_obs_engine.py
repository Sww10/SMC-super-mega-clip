"""Build a minimal, self-contained, portable headless OBS Studio engine inside _engine/obs/."""

from __future__ import annotations

import shutil
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_OBS_SRC = Path(r"C:\Program Files\obs-studio")
ENGINE_DIR = ROOT / "_engine" / "obs"

KEEP_CORE_MODULES = {
    "aja",
    "aja-output-ui",
    "coreaudio-encoder",
    "decklink",
    "decklink-captions",
    "decklink-output-ui",
    "frontend-tools",
    "image-source",
    "nv-filters",
    "obs-browser",
    "obs-ffmpeg",
    "obs-filters",
    "obs-nvenc",
    "obs-outputs",
    "obs-qsv11",
    "obs-text",
    "obs-transitions",
    "obs-vst",
    "obs-webrtc",
    "obs-websocket",
    "obs-x264",
    "rtmp-services",
    "text-freetype2",
    "vlc-video",
    "win-capture",
    "win-dshow",
    "win-wasapi",
}

KEEP_LOCALES = {"en-US.ini", "ar-SA.ini", "en-US.pak"}


def _ignore_pdb_and_bloat(dirpath: str, names: list[str]) -> set[str]:
    ignored: set[str] = set()
    dp = Path(dirpath)
    dlow = dp.name.lower()
    for name in names:
        low = name.lower()
        if low.endswith(".pdb"):
            ignored.add(name)
        elif dlow == "locale" and low.endswith(".ini") and name not in KEEP_LOCALES:
            ignored.add(name)
        elif dlow == "locales" and low.endswith(".pak") and name not in KEEP_LOCALES:
            ignored.add(name)
    return ignored


def prepare_engine(src_dir: Path = DEFAULT_OBS_SRC, dest_dir: Path = ENGINE_DIR) -> tuple[bool, str]:
    if not (src_dir / "bin" / "64bit" / "obs64.exe").is_file():
        return False, f"OBS source binary not found under {src_dir}"

    if dest_dir.exists():
        shutil.rmtree(dest_dir, ignore_errors=True)
    dest_dir.mkdir(parents=True, exist_ok=True)

    # 1. Copy bin/64bit (without .pdb)
    shutil.copytree(
        src_dir / "bin" / "64bit",
        dest_dir / "bin" / "64bit",
        ignore=_ignore_pdb_and_bloat,
        dirs_exist_ok=True,
    )

    # 2. Copy essential core/ modules (skips obs-browser 355MB, decklink, aja, webrtc, vlc, vst, rtmp)
    core_src = src_dir / "core"
    core_dst = dest_dir / "core"
    core_dst.mkdir(parents=True, exist_ok=True)
    if core_src.is_dir():
        for mod in core_src.iterdir():
            if mod.is_dir() and mod.name in KEEP_CORE_MODULES:
                shutil.copytree(
                    mod,
                    core_dst / mod.name,
                    ignore=_ignore_pdb_and_bloat,
                    dirs_exist_ok=True,
                )

    # 3. Copy data/ (libobs, obs-scripting, obs-studio, and kept obs-plugins data)
    data_src = src_dir / "data"
    data_dst = dest_dir / "data"
    for sub in ("libobs", "obs-scripting", "obs-studio"):
        sp = data_src / sub
        if sp.is_dir():
            shutil.copytree(sp, data_dst / sub, ignore=_ignore_pdb_and_bloat, dirs_exist_ok=True)

    obs_plugins_data_src = data_src / "obs-plugins"
    obs_plugins_data_dst = data_dst / "obs-plugins"
    if obs_plugins_data_src.is_dir():
        obs_plugins_data_dst.mkdir(parents=True, exist_ok=True)
        for mod in obs_plugins_data_src.iterdir():
            if mod.is_dir() and mod.name in KEEP_CORE_MODULES:
                shutil.copytree(
                    mod,
                    obs_plugins_data_dst / mod.name,
                    ignore=_ignore_pdb_and_bloat,
                    dirs_exist_ok=True,
                )

    # Empty obs-plugins/64bit folder (required by OBS module scanner when --only-bundled-plugins is used)
    (dest_dir / "obs-plugins" / "64bit").mkdir(parents=True, exist_ok=True)

    # 3b. SMC native 4-track audio plugin (built from native/plugin). OBS runs with
    #     OBS is launched WITHOUT --only-bundled-plugins (that flag made OBS ignore it), so it
    #     lives in obs-plugins/64bit/.
    for cand in (
        ROOT / "native" / "plugin" / "build" / "Release" / "smc-audio-sources.dll",
        ROOT / "native" / "bin" / "smc-audio-sources.dll",
    ):
        if cand.is_file():
            plug_dst = dest_dir / "obs-plugins" / "64bit"
            plug_dst.mkdir(parents=True, exist_ok=True)
            shutil.copy2(cand, plug_dst / cand.name)
            print(f"Installed SMC native audio plugin from {cand}")
            break

    # 4. Copy bundled ClipVault Lua scripts
    scripts_dst = dest_dir / "scripts"
    scripts_dst.mkdir(parents=True, exist_ok=True)
    for lua_src in (
        ROOT / "Smart_Replay_Mover.lua",
        ROOT / "obs_scripts" / "obs_clipvault_bridge.lua",
    ):
        if lua_src.is_file():
            shutil.copy2(lua_src, scripts_dst / lua_src.name)

    # 5. Copy GPLv2 License & official OBS Portable Mode marker
    lic = src_dir / "data" / "obs-studio" / "license" / "gplv2.txt"
    if lic.is_file():
        shutil.copy2(lic, dest_dir / "LICENSE_OBS_GPLv2.txt")
    (dest_dir / "portable_mode").write_text(
        "ClipVault Embedded Portable OBS Engine Mode\n", encoding="utf-8"
    )

    total_bytes = sum(f.stat().st_size for f in dest_dir.rglob("*") if f.is_file())
    return True, f"Prepared portable OBS engine at {dest_dir} ({total_bytes / 1048576:.1f} MB)"


if __name__ == "__main__":
    src = Path(sys.argv[1]) if len(sys.argv) > 1 else DEFAULT_OBS_SRC
    ok, msg = prepare_engine(src)
    print(msg)
    raise SystemExit(0 if ok else 1)
