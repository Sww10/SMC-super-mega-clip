# SMC — Super Mega Clip

An all-in-one, lightweight NVIDIA-style game clipping overlay, multi-track audio editor, and screen-time tracker for Windows — with built-in portable OBS & MPC-HC engines (zero external installs required).

## Features
- **Zero-Dependency Built-in Capture Engine**: Headless portable OBS engine pre-configured for Instant Replay & Recording.
- **Smart Auto Capture & Game Detection**: Captures fullscreen/borderless games + Desktop seamlessly (`Smart Auto` / `Full Screen` / `Game Only`), with multi-monitor mouse tracking and automatic per-game clip naming & sorting.
- **4-Track Isolated Audio**: Separate tracks for `Game`, `Discord`, `Mic`, and `Other Apps`, with an in-app **Audio Studio** timeline for per-track volume & mute regions.
- **Fast In-App Player & Lossless Trimmer**: Smooth waveform scrubbing, multi-cut segment trimming, MP4 export, and 1-click `<10MB` Discord compression + clipboard copy.
- **Google Drive Auto-Sync & PC Screen-Time Stats**: Optional Drive upload (with auto-delete to save disk space) and 7-day PC/app usage analytics.
- **Auto-Updates via GitHub Releases**: Built-in updater checks `version.json` and updates seamlessly while preserving user data.

## Download & Install (For Users)
Download the latest **`SMC_Setup.exe`** (or portable **`SMC_Release.zip`**) from the [Releases](https://github.com/Sww10/SMC-super-mega-clip/releases) page.

## Run from Source (For Developers)
```bash
pip install -r requirements.txt
python scripts/prepare_obs_engine.py
python scripts/prepare_mpc_engine.py
python main.py
```

## Build Release Package
```bash
python build_release.py
```
Generates `dist/SMC/SMC.exe`, `dist/SMC_Setup.exe`, `dist/SMC_Release.zip`, and `version.json`.
