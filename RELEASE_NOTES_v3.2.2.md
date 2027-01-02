## SMC 3.2.2

A major editor upgrade and stability release. Your clips and settings stay intact when updating.

### ✨ New

**Unified Single-Button Export + Unsaved Edits Prompt**
Edit video cuts, deleted sections, track volumes, mute regions, and track mixing all in one pass, then hit **Export** once to produce a single finished clip. Leaving or closing a clip with unexported edits now asks whether to **Export**, **Discard**, or **Cancel**.

**Real-Time Section Deletion (`Delete` with Live Preview)**
Mark any unwanted stretch (`Start cut` → `End cut`, or `Start cut` → seek/play) and press **Delete** (or the `Delete` key) to cut it out immediately:
- Deleted ranges show as dark-red `DEL` regions on the timeline and Audio Studio lanes, with removable red pills underneath to restore any section non-destructively.
- Playback **skips deleted intros, gaps, and tails in real time** during preview.
- **Export**, **Copy**, **Discord shrink**, **Share**, **Phone**, and **Cloud** all exclude deleted sections cleanly.

### 🛠 Fixed

**Player, Export & Sharing**
- Fixed multi-track clips losing audio tracks when uploaded to Discord, WhatsApp, or Phone/Cloud, and prevented 0-audio exports when exporting right after opening a clip.
- Fixed exporting non-MP4 source clips (`.mkv` / `.webm`) cleanly to `.mp4`.
- Fixed Discord shrink size estimation for cut clips so short cuts from large recordings don't get over-compressed or fail size checks.
- Fixed cut toolbar layout clipping on smaller windows/150% DPI, scrollable cut/mark pills, timeline click-to-select, keyboard shortcut focus, and background file locks on Delete / Replace.
- Fixed time-stretched playback (`0.5x` / `1.5x` / `2.0x`) mute-region drift and Media Foundation stream errors / format changes.
- Fixed Phone link thumbnail decoding blocking the UI thread and clipboard image paste filename collisions.
- Fixed Discord webhook theme preview MIME types (`image/png`).

**Recording Engine, Audio & OBS**
- Prevented queued replay saves from losing audio chunks and prevented custom launcher audio tracks (e.g. Steam) from double-capturing child game audio.
- Added debounce, automatic recovery on monitor disconnect/interruption, and accurate toggle + disk-usage checks for Second Screen Replay.
- Fixed Media Foundation encoder `MF_E_TRANSFORM_STREAM_CHANGE` handling, `Recording` `Drop` cleanup, NVENC unmap on error, and DWM-cloaked UWP window filtering.
- Fixed OBS WebSocket fragmented messages across read timeouts and OBS audio plugin timestamp underflow / track-switch double capture.

**Gallery, Settings, Stats & UI**
- Fixed Screen Time monthly comparison double-counting on 31-day months and Weekly Report copy height.
- Fixed UTF-8 panic in hex color parsing, high-ID shortcut clashes when restoring usual replay buttons, and bounds safety across Settings, Gallery, Setup, and Bring-in dialogs.
- Stopped Gallery hover previews immediately when opening menus, dialogs, or clips.
- Fixed Tour highlight pointing to Phone link, unknown-size updater progress display, and Cloud Worker validation/ownership checks.

### ⚡ Faster Builds (Developers)
- Switched release builds to ThinLTO + parallel codegen units and added a `[profile.fast]` profile (~2× faster clean release builds, ~10 s incremental rebuilds with `lld-link`).

### 📥 Install

- **Full installer (recommended):** Download **`SMC_Setup.exe`** below and run it. Your clips and settings stay untouched.
- **Standalone update (already have SMC installed):** Replace `SMC.exe` in `%LOCALAPPDATA%\Programs\SMC\SMC.exe` with the standalone **`SMC.exe`** below.
- **Portable zip:** Unzip **`SMC-v3.2.2-win64.zip`** anywhere and run `SMC.exe`.

> If Windows SmartScreen warns *"Windows protected your PC"*, click **More info** → **Run anyway** (SMC is not code-signed yet).
