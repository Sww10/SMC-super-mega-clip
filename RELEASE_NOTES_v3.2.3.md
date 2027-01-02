## SMC 3.2.3

Adds opt-in **Run as Administrator** mode so global hotkeys, mouse-button binds, push-to-talk, and screenshot shortcuts work reliably inside games running as Administrator. Your clips and settings stay intact when updating.

### ✨ New

**Opt-In Run as Administrator Mode**
- Added a **Run as administrator** toggle under **Settings → General → Windows** (off by default).
- Fixes Windows UIPI blocking global shortcuts, mouse-button keybinds, push-to-talk, and screenshot hooks while an elevated (Administrator) game window is focused.
- **Silent elevated startup:** When both **Start SMC with Windows** and **Run as administrator** are enabled, SMC registers a Windows Task Scheduler logon task (`HighestAvailable`, no execution time limit) instead of `HKCU\...\Run` so SMC starts elevated on sign-in with **no UAC prompt**.
- **Clean relaunch handoff:** Enabling the toggle relaunches SMC elevated after cleanly closing the current instance (`--wait-pid`); cancelling UAC leaves SMC open and reverts the toggle.
- **Cross-integrity single-instance wake:** Launching SMC from a normal (non-admin) shortcut, Explorer, or `--quit` cleanly wakes or closes an already-running elevated SMC instance.

### 📥 Install

- **Full installer (recommended):** Download **`SMC_Setup.exe`** below and run it. Your clips and settings stay untouched.
- **Standalone update (already have SMC installed):** Replace `SMC.exe` in `%LOCALAPPDATA%\Programs\SMC\SMC.exe` with the standalone **`SMC.exe`** below.

> If Windows SmartScreen warns *"Windows protected your PC"*, click **More info** → **Run anyway** (SMC is not code-signed yet).
