# SMC Rust: architecture

Goal: the fastest, smoothest, most dependable clip recorder on Windows. One small native
program, instant start, near-zero idle cost, and behaviour that is *proven by tests*, not by
trying it on a friend's laptop.

## 1. What the Python version taught us

Each item is a bug we actually shipped or fought, and the rule that now prevents it.

| Lesson | Rule in the rewrite |
|---|---|
| Silent recordings: OBS loaded only bundled plugins, our audio DLL was ignored. | The audio plugin is part of the install payload and **verified at startup**; a missing plugin is a visible warning, never a silent clip. |
| Replay length wrong (10 min button saved 5 min): OBS reads the *in-memory* profile, not the file. | Buffer length is pushed to OBS over the websocket (`SetProfileParameter`) and **read back to verify** (`smc-obs`). |
| Pressing replay buttons restarted the recorder; two presses in one second lost a clip. | `replay::SaveQueue`: presses are queued, answered with **one** save request, spaced 1.1 s, 15 s safety timeout. |
| Clips were a few seconds too long. | `replay::plan_cut`: cut at the first keyframe at or after the point (stream copy, no re-encode). Never longer than asked. |
| Whole UI rebuilt on every click -> hangs, dead-widget errors. | UI is **retained and reactive**: state changes update bindings, nothing is destroyed and rebuilt. |
| Theme engine patched colours after the fact; black boxes on light themes. | Themes are **roles, not hex**. The UI asks for `palette.accent`; there is no engine translating baseline colours. |
| Laptop scaling (125-150%) left a dead strip. | One DPI-aware layout system; no manual pixel maths anywhere. |
| Hand-rolled placement / geometry fights between toolkits. | One UI toolkit, one layout model. |
| Everyday programs showed up as "games". | `games::clip_name`: non-games are "Desktop", tested. |
| Hotkeys only saw the keyboard. | `hotkey::Hotkey` models keys **and** mouse buttons from day one. |
| New clip with no duration/thumbnail (file still being written). | A clip is *probed* only after an exclusive-open check; a failed probe is never cached. |
| An "8 s" clip stayed 20 s long: the app's own folder watcher held an exclusive lock at the moment of the cut, and the failure was swallowed. | Still to do in `smc-media`: retry a cut while the file is locked, and report a failed cut. One owner per new file: nothing else opens it until it is cut. |
| Finishing the Welcome Setup again reset the chosen microphone. | A form starts from the saved values; untouched fields are not written. |
| OBS was reachable from the whole network without a password. | `Engine` sets a random password on every start. |
| Every save rewrote the whole buffer (heavy on disks). | Planned: segment ring buffer (see 5, "Replay engine v2"). |

## 2. Principles

1. **Pure core, thin edges.** Decisions live in `smc-core` (no I/O, no dependencies). Anything
   that touches Windows, OBS, ffmpeg or the screen is a small adapter around it.
2. **Every behaviour has a test** before it has a UI.
3. **Never block the UI thread.** All I/O runs on worker threads / async tasks and reports back
   through typed messages.
4. **Fail visibly, recover quietly.** Errors are values (`Result`), shown as one clear message,
   and logged with context. No panics in release (`panic = "abort"` only works because of this).
5. **Idle means idle.** No polling loops when nothing is happening; wake on events.
6. **One source of truth.** State lives in one store; views only read it.

## 3. Crate map

```
smc-rust/
  crates/
    smc-core    pure rules: theme, replay slots + save queue + cut plan, hotkeys, game naming, config, how tracks are heard   [DONE, 38 tests]
    smc-json    tiny zero-dependency JSON (keeps key order, round-trips Arabic paths)                   [DONE, 7 tests]
    smc-obs     obs-websocket v5 client (own WebSocket/SHA/base64), replay length push+verify, save queue driver, starting/supervising the OBS process  [DONE, 29 tests vs a fake OBS + 1 opt-in against the real one; creating the OBS profile from scratch later]
    smc-audio   plugin control file + status, mic picker model, scene collection <-> native sources   [DONE, 13 tests; WASAPI device listing lives in smc-win]
    smc-media   ffmpeg/ffprobe: probe, thumbnail, keyframes, exact stream-copy cut, file-ready check  [DONE; clip library in library.rs; cuts, merge, mix, Discord copy, photo, film strip, waves in edit.rs]
    smc-win     Windows glue: global hotkeys + mouse polling, push-to-talk, WASAPI mics, tray, autostart, Explorer menu, DPI, PC info, folder and file dialogs, shortcut recording, copy / recycle files, window placement  [DONE]
    smc-store   settings.json: lossless Python-compatible read/write, migration, atomic save         [DONE, 9 tests]
    smc-player  plays a clip in a child window with Media Foundation + D3D11, mixes all sound tracks live  [DONE, 3 tests + example `play`]
    smc-share   uploads for a link, Discord webhook, copies into a cloud folder  [DONE, 6 tests + 1 opt-in against the real services]
    smc-recorder runs the recorder (ours or OBS) + shortcuts + game detection + clip finishing, without a window  [DONE, 7 tests + 2 opt-in]
    smc-engine  SMC's own recorder: one monitor with the mouse, four tracks of sound, the encoder of any card, replay on the disk (see 5)  [the main recorder since 3.1; examples `trial`, `flash`]
    smc-draw    drawing on a picture: pens, arrows, words, hidden parts, undo, strokes that become perfect shapes. Knows no window  [DONE, 10 tests]
    smc-phone   the small web server a phone in the same Wi-Fi gets clips from, its page, and the code for the camera. Knows no window  [DONE, 5 tests]
    smc-ui      the window (see 4)   [sidebar, gallery, Welcome Setup DONE, 8 tests]
    smc-app     binary: wires everything, single instance, updater, crash log
```

Dependencies point one way: `app -> ui -> {store, player, obs, audio, media, win} -> core`.
Nothing depends on `ui`. Adapters never depend on each other (`smc-recorder` is what combines them), with two exceptions: `smc-win` uses
`smc-audio` for the `MicSource` trait it implements, and `smc-share` uses `smc-win` for HTTPS.

## 4. UI decision (ADR-001, accepted 2026-12-12: Slint)

Candidates: **Slint**, **egui**, **iced**, **Tauri (webview)**.

Pick: **Slint**, because of what SMC's UI is: rounded cards, fade/slide animation, themed
colours, high-DPI, a custom frameless window. Slint is declarative with first-class animation and
properties, compiles to a native binary with a GPU/software renderer, and starts instantly.

* egui: immediate mode, great for tools, but animation polish and text rendering are weaker.
* iced: good, but the widget/animation ecosystem is thinner for a design-heavy app.
* Tauri: easiest to make pretty, but ships a webview (memory, start time) which fights "near-zero idle".

Because `smc-ui` is isolated and the core exposes plain data, the decision can be reversed without
touching any other crate.

**Prototype result (2026-12-12), on which the owner accepted Slint.** `prototypes/gallery`, Slint
1.19.1, release build, 10.6 MB exe, 1000 fake clips in a virtualised grid, 1180x740 window:

| | GPU (femtovg) | CPU (software) |
|---|---|---|
| Start | first frame 725 ms on the first run, 190 ms on the second | window in 43 / 15 ms; first frame not measured |
| Private memory at start | 165 / 117 MB | 9 MB |
| Private memory after scrolling | 198 / 148 MB | 13-14 MB |
| Scrolling | 175-180 fps, worst gap 22 / 16 ms | not measured (the renderer reports no frames) |
| Idle CPU | 0% | 0% |

* Works: frameless window, live themes from `smc_core::theme`, rounded cards, Arabic and mixed Arabic/English titles (checked in screenshots of both renderers).
* The GPU renderer misses the M6 memory budget (120 MB) and, on a first run, the 400 ms start. The software renderer is far inside the memory budget, but its smoothness must be judged by eye.
* Not checked: hover animation and dragging by hand, 125-150% DPI, other PCs. The prototype has no resizing by the window edges.
* License: Slint is GPL-3.0, royalty-free 2.0 (asks for a visible credit to Slint) or paid. Chosen: royalty-free (M6).
* Slint 1.19 needs Rust 1.95; the other crates stay at 1.82. The prototype is its own workspace for that reason.

Both renderers are compiled in. `smc-ui` draws with the CPU by default, because it saves 100-180 MB and
leaves the graphics card to the game; `SLINT_BACKEND=winit-femtovg` switches to the GPU. The real
gallery of M5 uses 13 MB with it.

## 5. Engines

**Recording** is done by our own engine (`smc-engine`) since 3.1. OBS (embedded, headless, websocket v5, wrapped by
`smc-obs`) is still in the package: it takes over if our engine fails within its first minute, or if the user turns ours
off. It goes once users have proven that it is not needed.

**Audio** keeps the native plugin (4 tracks: Game, Discord, Mic, Other; per-process loopback).
The control file protocol is unchanged (`mic=default|off|<endpoint id>`), so the existing DLL
keeps working and can be replaced by a Rust plugin later.

**Replay engine v2 (research).** OBS rewrites its whole buffer on every save. A segment ring
(record rolling 1-2 s `.ts`/fMP4 segments to disk, keep N, concatenate the last X on demand)
makes a save a cheap stream-copy concat of the last X seconds, exact to the keyframe, with no big
RAM buffer. This is the single biggest performance win available; it needs a prototype and a
disk-wear budget before it replaces OBS's buffer. Measured 2026-12-13: with a 20 minute button at 18 Mbit/s, obs64 had
3.0 GB of memory, 2.7 GB of which is that buffer.

**Own engine, stage 1 (prototype, `smc-engine`).** Desktop Duplication -> video processor (scale, BT.709 NV12) -> NVENC
through `nvEncodeAPI64.dll` itself (`nv.rs` is made by bindgen from the 12.1 header), everything on the card. Every step of
one clock gives a picture, so the number of a picture is its time; the sound is one line of samples on the same clock, with
silence filled in. Both go into 10 s files (`ring.rs`), old ones are deleted; a save feeds the files to ffmpeg (video copied,
sound to AAC). Measured 2026-12-13 on an RTX 4070 SUPER, desktop, 1080p60 at 18 Mbit/s, beside the running obs64:

| | obs64 | smc-engine |
|---|---|---|
| private memory | 3186 MB | 167 MB |
| processor, of one core | 27.5 % | 1.5 % |
| 3D part of the card | 16.2 % | 0.4 % |
| encoder of the card | 21.4 % | 21.4 % |

Saving 60 s took 0.28 s. A flash and a beep were 6 ms apart, the same through the whole clip. OBS does more at that time (four
tracks, microphone, scene), so the comparison flatters the model a little.
The replay writes about 8 GB an hour to the disk at 18 Mbit/s, and 2.8 GB of sound (four tracks, not compressed before a save).

**Stage 2 (four tracks, microphone, mouse).** `programs.rs` decides who is on which track, by the rules of the OBS plugin;
`sound.rs` has a thread for every program (process loopback) and the microphone; `mix.rs` adds every packet at the moment it
was heard, so silence, late starts and several programs need no care, and writes what is older than 150 ms. All tracks are in
one line of eight channels on the disk; the save makes four named tracks of it. `hear` changes game, microphone and loudness
at once (push-to-talk is muting track 3). The mouse is drawn on the card (`pointer.rs`, shaders made by `fxc`, see
`pointer.hlsl`). After the PC slept the engine ends with `Paused` and a new one has to be started.
Checked 2026-12-13 with test tones: game, Discord and another program each only on their own track; a flash and a beep 14 ms
apart; a program that becomes the game changes its track without a gap; the pointer is where it should be; 191 MB, 4 % of one
core, 60 s with four tracks saved in 0.45 s. Not checked: a real voice (the microphone of this PC was silent, also for
ffmpeg), a real game, full screen of its own. Not there: noise suppression, HEVC and AV1, HDR, AMD and Intel.

**Stage 3 (inside SMC).** Settings > Recording > Engine (`own_engine`). The
worker of `smc-recorder` either talks to OBS or owns our engine (`own.rs`); the app sees the same states and events, plus
`State::own`, `how` and `why_not_own`, which the settings page shows. OBS does it after our engine failed within its first
minute (until a setting changes).
* A save only notes which files it needs (`Engine::take`); the thread that finishes clips writes them. `Ring` deletes nothing
  that somebody still reads, and everything when it ends. The replay lies in `replay/` of the data folder; leftovers of a
  crash go at the next start.
* A recording (`write.rs`) reads the replay while it grows and gives it to one ffmpeg, pictures through stdin and sound
  through a named pipe, so a slow disk never holds up the pictures. Lessons about ffmpeg: raw pictures without a time make it
  hold back everything until the end (`-use_wallclock_as_timestamps`, then `setts` for the exact time); without `delay_moov`
  the sound of a fragmented file is 21 ms late. The file is fragmented while it grows and an ordinary one at the end.
* With instant replay off nothing runs until a recording starts.
* The engine can go on with another monitor without a gap in the replay: the one with the mouse, or the one with the game.
* Push-to-talk: the louder of now and 150 ms ago counts, so the end of a word is not swallowed.
Checked 2026-12-13 (RTX 4070 SUPER, two monitors): `tests/real.rs` with our engine (two lengths at once during a recording,
changed quality, quitting while it records), switching between both in the settings while SMC runs, the second monitor and
back, sound and picture of a recording as far apart as in a replay, ffmpeg killed in the middle: the file plays to its last
second. Ready after 0.2 s. Not checked: a real game, a real voice, push-to-talk by hand, a card under full load.

**Stage 4 (every card, every encoder; on for everybody).** `encode.rs` goes down a list until something gives a picture:
NVENC itself -> the encoder Windows knows (Media Foundation, `windows_way.rs`; AMD and Intel) -> ffmpeg with `_amf` / `_qsv`
/ `_nvenc` by the maker of the card (`soft.rs`) -> the same with H.264 -> x264 on the processor. Each way makes a short trial
run first, so a driver that only says it can is skipped. H.264, HEVC and AV1.
* Media Foundation on NVIDIA wants its result taken before it asks for more, so `send` puts finished pictures aside.
* Game Only hides everything else (`View`): the window of the game is cut out, and without a game the picture is black. A
  disabled stream of the video processor crashed the driver, so black is a sheet that is drawn.
* Noise reduction is RNNoise (`nnnoiseless`, 10 ms at 48 kHz). Upright monitors are turned on the card.
Measured 2026-12-13 (1080p60, 18 Mbit/s): 5-12 % of one core and 106-150 MB through the card, about 20 % and 300-350 MB
through ffmpeg, about 90 % with x264. Not checked: AMD and Intel cards, an upright monitor, a real voice.

## 6. Roadmap

1. **M0 (done)**: `smc-core`, tested. Behaviour of the Python version captured as unit tests.
2. **M1 (done)**: `smc-store` reads and writes the Python app's `settings.json` without losing a key; `smc-media` probes, finds keyframes, cuts exactly (tested against real ffmpeg, mkv and mp4, all audio tracks kept), and waits for files to finish writing.
3. **M2 (done)**: `smc-obs` talks real obs-websocket v5 (handshake, auth, requests, events) and is tested end to end against a fake OBS server; the replay length is pushed, the buffer restarted and the value read back; button presses share one save request. `smc-audio` writes the plugin's control file and models the mic choice.
   **Checked against the real OBS 33.0.1 (obs-websocket 5.7.6)** with `tests/real_obs.rs`. What the real one taught us, now also in the fake:
   * It accepts connections 1-2 s before it is usable and answers 207 until then (`is_ready`).
   * Right after a stop it reports "inactive", answers OK to a start, and ignores it. The start is repeated until the buffer really runs.
   * Errors are 500 (already running) and 501 (not running), mostly without a comment. A stop takes about 0.3 s. Two saves in a row give one file.
   * It quits cleanly on `WM_CLOSE`, in 0.4 s, but only if no recording runs (else it asks in a hidden window) and no idle websocket client is left. `Engine::stop` handles both.
   * It listens on all network interfaces and can not be told otherwise, so every start gets a new random password.
   * If SMC dies, OBS is closed by Windows (job object). If OBS dies, `Supervisor` restarts it after 1, 3, 10, 30 s, then gives up and says so.
   * A 12 s buffer saves about 11 s: OBS drops whole keyframe groups. That is why `buffer_seconds` asks for one second more.
   Still open: creating the OBS profile and scenes on a fresh install. The engine expects the ones the Python app made.
   **Native audio plugin, checked 2026-12-12:** builds cleanly with `native/build_native.bat` (MSVC 19.44, libobs 33.0.1). In the real OBS, two test tones were fully separated between track 1 (game) and track 4 (other). Not checked with sound: Discord and the microphone. The scene stores the plugin's `control_dir` as a full path, so whoever creates or moves an engine folder must rewrite it. `_engine/obs/core/smc-audio-sources/` holds an older build that OBS does not load.
4. **M3 (done)**: `smc-win`, on Microsoft's `windows` + `windows-registry` crates (the workspace's first external dependencies):
   * Hotkeys: `RegisterHotKey` for keys; 10 ms polling only while a mouse button is configured, or when another program owns the combination (reported as `Shared`). Pause/resume while recording a shortcut; a key still held afterwards does not fire.
   * Push-to-talk, active microphones (WASAPI), tray icon, per-monitor-v2 DPI.
   * Autostart also sees (and, when the user turns it back on, clears) Task Manager's off switch, which the Python app missed.
   * Autostart and the Explorer menu use the Python app's registry keys, so an upgrade replaces its entries.
   * Known limit: while a game runs as administrator and SMC does not, Windows hides mouse buttons and push-to-talk from SMC. Registered keyboard hotkeys still work.
   * Not checked yet: physical mouse buttons (simulated input only), and clicking the Explorer menu entry (registry tests use a scratch key).
   **Python 2.1.7 checked and fixed, 2026-12-12** (the copy in the repository root, driven in an isolated folder with the real OBS): websocket password, clip length when the file is locked, microphone kept by Welcome Setup, no accidental save while recording a mouse shortcut. Not released yet.
5. **M4 (done)**: `smc-ui` (`smc.exe`, 9.8 MB): frameless window (drag, resize by the edges, maximize), themes, sidebar, status bar, toasts, Welcome Setup in five steps.
   * Welcome Setup edits a draft (`draft.rs`, unit tested) and writes it on Finish. A shortcut is refused when anything else uses it, also one that the page does not show. The clips folder is tested with a real write.
   * Shortcuts are recorded as key codes, so an Arabic keyboard layout does not matter, and only while SMC is in front.
   * Settings live in `%LOCALAPPDATA%\SMC\v3`, apart from the Python app's. "Start with Windows" and the Explorer menu are saved but **not applied** until v3 replaces the Python app.
   * Measured (release, CPU renderer): window after 52 ms, 8 MB private / 28 MB working set, idle CPU 0.
   * Checked with real mouse and key input at 100% scale: drag, resize, maximize, recording a shortcut, the microphone list. `examples/shots.rs` takes a picture of every page. Not checked: the folder dialog by hand, 125-150% scale, several monitors, AMD/Intel cards.
   * Still to do: keyboard navigation and screen readers; the mic-mode and highlight-marker shortcuts.
   **M4b (done): the recorder is connected, SMC records.** New crate `smc-recorder` (no window, tested alone): one thread owns OBS and the shortcuts, one finishes clips.
   * `smc-obs::setup` writes a complete OBS profile and scene collection named `SMC` before every start, so a fresh install, a moved folder and a damaged file need no special case. The Python app's `ClipVault` profile is not touched. Video follows the shape of the screen (ultrawide is not stretched) and is never larger than it.
   * Quality, capture mode, clips folder and noise filter restart OBS (about 3 s); a running recording is finished first. Everything else is applied while it runs.
   * If the NVIDIA encoder does not start, it records with the processor and says so. AMD and Intel encoders are not used yet.
   * Every save tells its result: a chime and a message over the game that never takes the focus and is left out of recordings. A cut that fails keeps the full footage.
   * Closing the window hides it in the tray. A second start opens the first copy. `--minimized` starts hidden.
   * Checked with the real OBS (`tests/real.rs`, from an engine folder without any config): two buttons in one save, quality changed and program quit in the middle of a recording. Checked by hand with the release build: shortcuts while hidden, sound of two programs separated on tracks 1 and 4, OBS gone after killing SMC, 10 MB and idle CPU 0 for `smc.exe` itself.
   * Not checked: a real game (detection, game capture, messages over exclusive fullscreen), push-to-talk with a real microphone, Discord sound, the processor fallback, several monitors.
   * The engine is looked for next to the program, then in this repository. ffmpeg must be on PATH or next to the program. The installer brings both; `SMC_DEV_ENGINE` in `.cargo/config.toml` names the one of the repository.
6. **M5**: make it look like the Python app, page by page. Reference: pictures of the Python window, taken from an isolated copy.
   **M5a (done): window and Gallery.** This replaces the frame, sidebar and Record page of M4.
   * `dock.rs`: the window stands at the left edge over the full height, in front of everything and without a taskbar button. 365 px sidebar; a page slides it open to 1285 px (less on small screens). A click next to it, Esc or the shortcut hides it, as in Python.
   * `smc-media::library`: scan, filter, sort. Files still being written are left out. Lengths and pictures are kept in `clips.json` and `thumbs` in the data folder, made by ffmpeg in the background. No folder watcher: it looks again when the window opens, after a save and with the refresh button.
   * Gallery: months, pages of 6 to 24, search, games, favorites, edited, sort, select and delete several, import, menu on right click (open, favorite, copy, show, rename, delete). Deleting uses the Recycle Bin.
   * A page never has more than 24 cards, so the grid is not virtualised.
   * Checked in the release build by messages to its window: open, slide, hide, record and see the clip appear, game list, sort, favorite, menu, copy, delete. 13 MB private, idle CPU 0.
   * Not checked: 125-150% scale, several monitors, rename and import by hand, hundreds of clips, smoothness judged by eye.
   * Not there yet compared with Python: hover preview, merging whole clips, Drive, update badge.
   **M5b (done): player, timeline, cutting, sound mix.**
   * `smc-player`: no extra downloads. One thread decodes on the graphics card and draws into a child window that lets the mouse through; one mixes all tracks to the speakers. The sound card is the clock, late pictures are dropped. Speed keeps the pitch (WSOLA). Dropping `Player` releases the file.
   * Measured on a 31 s 1080p60 clip: jumps 9-19 ms and exact to the frame, every picture shown at 1x and 2x. SMC takes about 165-210 MB while a clip is open and is back at 27 MB ten seconds after the window closes; hiding the window closes the engine and keeps the position.
   * The child window covers everything Slint draws below it. So it hides while a question is open, the Discord sizes are a row above it, and only one toast shows at a time.
   * Rules for cuts: `smc-core::cuts`. Saving copies the stream, so a cut starts at the key frame before the mark (up to about a key frame interval early). "Replace" puts the old clip into the Recycle Bin; Python deleted it. Results that lost a sound track are removed and reported.
   * Highlights are in `marks.json` in the data folder; pictures go to `Photos` in the clips folder, Discord copies to `discord` in the data folder.
   * Not there yet compared with Python: muting only a part of a track (Audio Studio regions), hover preview, tooltips, setting a marker by shortcut while recording.
   **M5c (done): Capture, Settings, Statistics pages.**
   * `prefs.rs` + `prefs.slint`: every change is saved and given to the recorder at once. Quality, capture mode, noise filter and clips folder restart OBS, so they are refused while recording. No two shortcuts may share keys.
   * Audio levels are ours (`audio_levels` in the settings) and sent to OBS after every start; Python left them in OBS's own files. A muted microphone stays muted with push-to-talk.
   * A new clips folder keeps the old one in the Gallery (`library_folders`). `smc-media::folders` looks for other folders with videos, for at most 40 s.
   * `smc-core::stats` + `usage.rs`: every 5 s the program in front gets 5 s, unless nobody touched the PC for 5 minutes. `stats.json` in the data folder, written every 30 s, 400 days. Playing with a controller only does not count as touching (same in Python). "Free up space" only offers old clips inside the clips folder that are neither favorite nor edited, and uses the Recycle Bin.
   * OBS takes the keyboard when it starts, even hidden. `Engine::give_back_keyboard` returns it within about 0.1 s.
   * Checked with the release build and the real OBS: levels arrive in OBS, preset restarts it, shortcuts recorded and clashes refused, length typed, push-to-talk shown live, mode switched by key, refusal while recording, folders found, time counted. 16 MB private.
   * Not checked: levels by ear, choosing another microphone, changing the clips folder and cleaning up by hand, controller play, 125-150% scale.
   * Not there compared with Python: custom encoder/bitrate, following the mouse between monitors, switching single OBS sources, "only clips I added", setting a highlight by shortcut.
   **M5d (done): Share & Cloud page** (replaces Python's Google Drive page).
   * `smc-share`: GoFile, Catbox and Filebin give a link without an account; a Discord webhook posts the clip in the user's own channel. `smc-win::http` sends files with WinHTTP, so no TLS library is needed. Clips are only sent when the user presses Share; nothing is uploaded by itself.
   * Browsers play only the first of our four sound tracks, so a clip is first copied with all tracks mixed into one (the player's volumes count). For Discord it is shrunk below 10 MB.
   * One upload at a time, the rest wait. `uploads.json` in the data folder keeps the last 100 links with what is needed to delete them. Catbox can not delete.
   * Cloud folder: Google Drive, OneDrive, Dropbox, MEGA, iCloud or any folder. SMC copies into `<cloud>/<name>/<game>/` and the cloud program uploads. "Remove from this PC" uses the Recycle Bin, only after the whole copy is there.
   * Checked with the release build and a generated clip: GoFile and Filebin up and deleted again, the Filebin file downloaded and identical, cancel, link in the clipboard, automatic copy, removal after the copy. 18 MB private.
   * Not checked: a real upload to Catbox (it can not be deleted) and to Discord (needs a webhook), the real Google Drive and Dropbox programs, files over 30 MB.
   * Left out: Litterbox (403 from here), Streamable (no official upload API).
7. **M6 (done): installer, updates, part of Windows.**
   * `packaging/release.py` builds everything into `C:/smc_build/release/<version>/`; `--final` makes the one that replaces the Python version (same AppId, folder and `SMC_Release.zip`), without it a beta beside it. 94 MB to download, 326 MB installed (Python: 298 MB to download). No administrator needed.
   * OBS 33 refuses to start without any folder of `core`, so all are shipped, but `obs-browser` (300 MB of Chromium) is replaced by an empty module (`packaging/obs_browser_stub.rs`). Visual C++ runtime lies beside OBS; `smc.exe` has its own inside. FFmpeg is the shared GPL build of BtbN. The release contains no path or name of the PC it was built on (checked by the script).
   * Updates (`update.rs`): `version.json` is read 20 s after the start and every 12 h. Installed only on request, never during a recording, and only if `installer_sha256` in the manifest matches; without that line the website is opened instead. SMC ends OBS, starts the installer, and is started again by it.
   * First start without settings: settings, statistics and highlights of the Python app are copied. Its files stay.
   * `SMC.exe <video>` plays it in full screen in the running copy. `--quit` ends the running copy properly (the installer uses it), `--unregister` is for the uninstaller.
   * A crash of the Rust part leaves `last-crash.log` in the data folder; never sent. Crashes inside Windows or driver code are not noted.
   * Slint is used under its royalty-free license, so the About tab shows its badge. It must stay.
   * Checked with the real installer in a folder of its own: install, take over of settings, recording and playing without ffmpeg or OBS on the PC's PATH, update in place (manifest from a file; downloading checked separately against GitHub), quitting during a recording keeps the clip, uninstall leaves nothing but the data. Window after 0.4 s.
   * Not checked: a PC without Visual C++ runtime, replacing a real Python installation, the two Windows switches by hand (their registry code has tests), idle CPU. The installer is not signed, so Windows SmartScreen will warn.
   * **Beta 2, from using beta 1:**
     * Full screen: the picture never changes size. It is drawn once at full size; when the mouse moves the child window gets lower by the height of the buttons (`Player::place(.., free)`, `DXGI_SCALING_NONE`), so they appear over its bottom edge, and go with the mouse pointer after 2.2 s. "H" does it at once.
     * Full screen gives way: once the user was in it and goes to another program, SMC leaves the topmost layer and steps behind that program; back in front, it is topmost again (`screen::stay_on_top`).
     * `smc-core::sound::Heard` is how a track is heard: gain and silent stretches. The live mix, "Save mix", Discord copies and shared links all use it. Dragging over a wave mutes a stretch, a click jumps there, right click brings it back; the play button on a track mutes all others, as in Python. (Since beta 6 see below.)
     * Found folders can be ticked and added together, or all at once; a folder inside one that is added already is left out.
   * **Beta 3:** Media Foundation lists the sound tracks of an mp4 back to front (mkv not), so in betas 1 and 2 the player gave every track the volume and the play button of another one: "Game" played "Other apps", "Discord" played "Mic". Recordings were right all along. `smc-player` now asks Windows about a tiny file (`order.mp4`: one channel, then two) and turns the list round if needed; checked against ffmpeg's tracks of a real recording.
   * **Beta 4:** a program that turned out to be the game stayed on track 4 ("Other apps") for five more seconds while it was on track 1 already (also in the Python version, same plugin). `smc-audio-sources.cpp` now takes it off track 4 in the moment track 1 is heard. Checked in OBS with a tone that becomes the "game" half-way: before about 5 s on both tracks, now 0 s on both and no gap. The recorder also looks for the game before it starts OBS, so a game that is visible then begins on its own track.
   * **Beta 5:**
     * The timeline of a long clip is there about ten times sooner. Each of the 12 pictures is fetched by its own jump into the file, and the sound is read in up to 12 places at once, below normal priority; pictures and waves appear as they get ready. 29 minutes, 480 MB: pictures 8.5 s -> 0.4 s, waves 3.5 s (after the pictures) -> 0.9 s (at the same time). `smc-media::timeline` keeps the result of the last 60 clips in `timeline/` of the data folder (about 30 MB).
     * Pictures and sound tracks share one panel and one time axis: same beginning, same end, one playhead through all, cuts shaded across the tracks.
   **Beta 6:**
     * Leaving full screen: the page's `Stage` tells its place again every 50 ms (the last `changed` was sometimes never told while the window shrank), only the page in use tells it, and the picture is hidden for 130 ms after a change of size.
     * Files keep the four tracks: "Save edit", "Merge" and "Save cuts" go through `edit::save_edit` (nothing changed in the sound: lossless copy; otherwise every track is made anew for itself). Only what leaves the PC is mixed into one track: "Copy" (player and gallery, `gallery::mixed_copy`, files in `<data>/copies`, the newest 4), Discord and links. "Copy" in the player takes the cuts too.
     * Sound that is made anew begins at the key frame the picture begins at. `-aac_coder fast`: the usual coder of FFmpeg 9.1 never ends on mono at 192k with digital silence.
     * Mute stretches are listed below the cuts (click: go there, x: remove).
     * "More options": `Config::custom`, used when `quality` is "custom"; `Config::picture()` is what to record with. Above 60 fps the profile needs `FPSType=1`/`FPSInt`; OBS does not know 120 as a common rate.
   **Beta 7:**
     * Encoders H.264, HEVC, AV1 (NVENC) and the processor, files MP4 or MKV. What the card refuses steps down by itself: HEVC/AV1, then H.264, then the processor. HEVC cut into an mp4 gets the tag `hvc1`.
     * Full screen: the buttons are a window of their own (`ui/bar.slint`, `src/bar.rs`), layered and see-through, owned by the main window and never taking the keyboard (`smc_win::screen::float/fade`). Its background colour is a hole.
     * Double clicks on the picture are counted in `App::tap`, as Slint missed some. The first click waits 280 ms, so a double click never stops the clip.
     * Letter keys also work with the Arabic keyboard layout.
     * `Player::set_taste`: jumping in a paused clip is heard for 110 to 280 ms. On with the headphones button, only while the audio tracks are open (`scrub_sound`).
     * Gallery: a clip plays in its card after the mouse rested on it for 450 ms (`src/preview.rs`, `PreviewSpot`, setting `hover_preview`).
     * Settings, Library: the folders are in a list that folds; found folders are ticked, then added.
   **Beta 8:**
     * Gallery: up to 96 clips on a page, or all (`clips_per_page` 0). Every row has a known place (`ClipRow.above/rows`), so only rows in view exist and only their pictures are read (`Library.picture`).
     * The title of a month stays on top while its clips are in view; a list of months shows only one of them.
     * Messages over games (`smc_win::notice`) are drawn with GDI+ into a window with an alpha channel. "Clip saved" has the clip's picture and "Open"; only then does the card take clicks. For 7 s the shortcut of SMC opens that clip too.
     * Messages in the window have "Open" after a cut, an edit and a merge (`App::toast_about`, `App::open_made`).
   **Beta 9:**
     * `places.rs`: where the last 8 clips were left, shared by the preview in the Gallery and the player; in memory only. Within 0.6 s of either end a clip starts over.
     * The Gallery keeps its place (`Library.scroll`) while a clip is open.
     * Messages are as wide as their words (`Painter::width`, `Toast`).
     * A ".ts" file counts as a clip only with the marks of a video stream: TypeScript files have the same ending.
   **Beta 10.** `smc-recorder/screens.rs`: recording follows the mouse between monitors (`follow_mouse_monitor`). It
   changes `monitor_id` of "Display Capture" while OBS runs, only after the mouse stayed 200 ms, and hides the game's
   picture while the game is on another monitor. `smc-win/monitor.rs` lists all monitors. Shortcuts have a settings page
   of their own (ids 5 to 9 are new: mark a moment, open / copy the last clip, mute the microphone, follow the mouse).
   Marked moments are kept as times in the recorder and become highlights of every clip they lie in (`Saved.marks`).
   `games::listed_under` decides whether a folder is named after a game; the user's word (`not_games`, `are_games`,
   right click on a clip) counts more. Files are never moved. `Library.last` is the card of the clip watched last.
   The wheel moves every page through `Glider` (`widgets.slint`): Slint's own glide starts from a standstill at each turn.

   **Beta 11.** `smc-win/bin.rs` reads Windows' Recycle Bin (`$I` / `$R` files); the page "Bin" shows only clips of
   the folders SMC knows. A message can carry an action (`Press::Open`, `Press::Undo`).
   `feedback.rs`: reports and the one-time rating go to a Discord webhook. `release.py` reads it from
   `C:/smc_build/reports.txt` and puts it scrambled into the program. It is not secret from somebody determined: if it
   is misused, make a new one and release again. Without it, GitHub's "new issue" page opens. The report page shows all
   that is sent; the Windows user's name is cut out of paths.
   **3.0.1.** Clips of other recorders (Medal: HEVC or AV1) need decoders that many PCs lack. When Windows can not open
   a clip, `smc-player/pipe.rs` takes the pictures from the bundled FFmpeg (at most 1440p60, one process per jump); the
   sound still comes from Windows. `SMC_PLAY_WITH_FFMPEG=1` forces this way in a debug build.

   **3.1 (beta).** *Screenshots.* `smc-win/capture.rs` copies one picture of a monitor with Desktop Duplication (GDI if
   that fails); `smc-media/shots.rs` names and finds the files (`Screenshots\<game>\` in the clips folder);
   `smc-ui/pick.rs` has the window to choose a part (`PickWindow`), which shows the picture taken when the
   key was pressed and takes nothing before the user confirms. The clipboard gets the picture before the file is written.
   The page is laid out like a photo library: rows of one height that fill the width (`fill`), a title for every day, albums
   for games, favorites, several at once. It is the second half of the Gallery (`GalleryHead`): both halves have the same two rows, and nothing on their left
   side changes its place. The viewer grows out of the tile and goes back into it (a tile says where it is while its picture is open); pulled
   down it closes, pulled aside the neighbour comes along (`slide`; five pictures around it are read ahead), the wheel and a double click look closer, and only then the whole file is read.
   *Drawing.* `smc-draw` keeps the picture as it was and a list of marks over it. A line is drawn from the distance of every
   point to it, kept for each square of 256 points: so it may cross itself without getting darker, and only new pieces are
   computed while the hand moves. The window shows the squares, and gets new ones only where something changed. A hand that
   rests 0.85 s asks `shape.rs` what it drew. Words are written by Windows (GDI+), because Arabic has to be joined.
   A saved picture opens in the same window, standing on an empty monitor; what comes out is a new file.
   `lift` takes marks out of the picture, `pull` shows them moved, turned or grown, `keep` puts them back in their old places.
   *First start.* `start.rs`: a picture of the window, out of focus, lies behind Welcome Setup (`take_snapshot`, the setup
   hidden for that moment); `Intro` hangs on one clock (`t`); in the tour, `TourSpot` inside a button says where it is.
   *Themes.* `theme.rs` makes them from three recipes: `neon`, `night`, `day`. Light ones need `Theme.warn`, `good` and
   `shadow` instead of fixed colours; what lies on a picture stays dark in every theme.
   Own themes (`studio.rs`, `studio.slint`) are kept as `id|code` in the settings; a code is one line of text
   (`Palette::code`, "SMC1;..."). All of SMC is painted with the draft while it is made. A suggestion goes to Discord
   (`feedback.rs`), and the developer puts its line into `themes.txt` of the repository, which every SMC reads twice a day
   and keeps beside the settings. `SMC_THEMES=<file>` tries it out. The page may run through five colours: `Backdrop`
   shows a piece of it where something has to be hidden.
   *To the phone.* `smc-phone` serves one page on port 47010 (up to 47013) with a random key in its address; only what was
   offered can be fetched. It is plain HTTP inside the house, because no browser trusts a certificate we could make; so it
   only runs while something is sent and ten minutes after, unless the user wants it always. The first time, one firewall
   rule (local network only) is made with administrator rights. `Tools::for_phone` copies H.264 and HEVC with one mixed
   sound track, and converts the rest. Windows can not take part in AirDrop, and a web page can not write into the Photos of
   an iPhone: there the last step is Share, Save Video. `SHORTCUT` in `phone.rs` is the place for an iOS shortcut that does
   it in one tap. `SMC_PHONE_LOCAL=1` keeps a debug build on this PC, so that Windows asks nothing.
   *Answers.* `answers.rs`: a webhook can only be written to, so the developer answers in `replies.txt` of the repository, below
   the number of the report (40 random bits, only in the Discord card). SMC reads the whole file every two hours, only
   while a report is younger than 60 days. The file is public. `SMC_ANSWERS=<file>` tries it out.
   While a clip is open, the key saves the clip's own picture. `SMC_KEEP_CLIPBOARD=1` keeps a debug build away from the
   clipboard. *Open with.* Every installed copy offers itself there (`ExplorerMenu::offer`); the setting only adds the entry
   in the menu itself. *Games' own videos.* `smc-media/programs.rs` knows the folder of a game or
   program by what is in it (a program file beside its libraries or data, marks of the shops), and neither "Find clips" nor a
   folder that was added goes into it; `sort_out_games` takes such folders out of the Gallery once. *Drives.* "Find clips" searches all drives side by side, each with its own time limit, and starts
   with the user's real Videos folder (it may lie on another drive). Folders that are links to another drive are followed.

   `python.rs` replaces the Python version: it keeps clip folders and favorites, deletes only files it knows by name, and
   does nothing in a beta. `zip_url` in the manifest is empty, so the Python updater takes the installer (it starts SMC
   afterwards, because Python installs silently). The finished version also removes the beta.
   "Remove SMC" runs the uninstaller with `/CLEAN=1`, which also deletes `%LOCALAPPDATA%\SMC\v3`, never `Clips`.
   `iscc /DTry` makes an installer with its own name and data, to try it beside a real SMC.

8. **M7**: feature parity checklist signed off against the Python app, then ship as v3.

**Verified on real Windows (2026-12-12):** M0-M2 build and pass on Windows 11 with Rust 1.100.1
(MSVC) and FFmpeg 9.1: the exact-cut tests ran against real ffmpeg, and the `share_mode(0)` lock
check was tested against files held open for writing.

   **3.1.0-beta.6.**

   *Readable words.* `Palette::legible()` gives every ink for the ground it stands on (`accent-ink`, `soft-ink`, `second-ink`,
   `panel-ink` in `theme.slint`), so a theme can not hide a word. Whoever makes an element uses these, never `accent` for
   words. The sidebar may run through several colours (`side`, `side_angle`). Themes that left the program: `after()`.

   *Community (`community.rs`, `cloud.rs`, `../cloud`).* A Cloudflare Worker with a D1 database keeps the themes people share,
   their ratings, and the letters to the developer; `cloud/README.md` has its addresses. (Until beta.6 suggestions waited
   for the developer.) Discord buttons open a page of the server; a link is signed (HMAC) and opening it changes nothing. One vote for a
   person (a random number), not for one's own theme, at most four from one address. The program knows only the address
   of the server (`SMC_CLOUD`, from `C:/smc_build/cloud.txt`), then not the webhook. Without a server: webhook or GitHub for
   letters, `themes.txt` and `replies.txt` for the rest, and no ratings. Taken themes lie in the settings (`taken_themes`).

   *Straight into an app on the phone (`smc-phone/app.rs`).* ES File Explorer's WiFi Transfer is GCDWebUploader: `GET /` has
   "fileupload" in it, `POST /upload` takes `path` and `files[]`. SMC knocks at the last address, then at ports 5050, 80 and
   8080 of the home network, only after the user asked to send something. Checked against an imitation, not against a phone.

   *Gallery.* `lists.rs` (names and paths in the settings), `bring.rs` (finds clips in the usual places; they stay where they
   are), the Bin with choosing, and `delete_forever`. `App::covered()` says whether something lies over the page: the video
   is a window of its own and has to hide then.

   *A trial build leaves Windows alone* (`FOR_TRYING` in `system.rs`): it once took the place of the installed SMC in autostart.

   **3.1.0-beta.7.**

   *SMC's own page on the phone (`smc-phone`, `page.html`).* The first way now; the other app is the second (`phone_other`).
   After the first yes the key stays and the server is always there (`phone_stays`). The page asks `list?on=1` about once a
   second, so `Server::here` knows whether somebody looks: then a click on Phone sends without opening anything. The server
   counts what it sent, and the page starts one download after the other. `clips` and `want/<id>` let the phone take a clip,
   `put/<name>` lets it bring videos and pictures (nothing else, 20 GB at most, `.part` until whole, a name that can not
   leave the folder). The page moves to `<pc>.local` if the phone finds it, so a new number from the router does no harm.
   Checked with Edge as an iPhone (look, take, download, bring); not with a real one. Saving into Photos stays Share, Save Video.

   *Statistics.* `smc-core/stats.rs` also keeps hours, a story of spans, the longest sitting and breaks; older days have only
   sums. `report.rs` makes the words and the week card, `usage.rs` the page. The week begins on Sunday. Storage is gone from it.

   *Opening (`dock.rs`).* The window glides in from the edge while it fades in (`screen::fade_to`, cloaked until the first
   step), the lines of the sidebar follow (`Arrive`), pages come up (`Enter`). `hide_window` stays immediate for everything
   that needs the screen; only the user's own closing is animated. Off when Windows animations are off.

   *Community.* Publishing is at once, the developer can hide a theme from Discord; the same id from the same voter changes
   it. `shared_themes` remembers which own theme is which on the server. The setup shows them too.

   *Bin.* Only real clips: `.ts` is told from TypeScript by its content (`library::is_clip`).

   *Logo.* `assets/smc.svg`; `smc.ico`, `smc.png` and the phone's `icon.png` are made from it. Up to 40 pixels a plainer drawing.

   **3.1.0-beta.8.**

   *The page of the phone, new (`page.html`).* Three tabs: clips, screenshots, link. `library` gives everything at once
   (lists, games, stars), `news?v=N` waits up to 8 s until something is newer than N, so both sides know at once and nobody
   asks every second. `view/<id>` of a library clip waits until its copy for the phone is made (H.264/HEVC is copied, not
   encoded), so a tap plays: 0.76 s in Edge. Nothing downloads by itself any more. `star`, `list`, `delete` (bin only), `do`
   (replay, record, shot) are the buttons of the program. At most six copies are kept.

   *Phone link (`link.slint`, `phone.rs`).* Texts, links and files, both ways, in one feed; `text` from the phone goes to the
   clipboard of the PC at once. The other way the page shows what was copied here and one tap takes it: only if
   `phone_clip` is on (off at first), and never what password programs mark as secret. A browser may not read or write the
   clipboard without a tap, and iOS allows the new clipboard calls only over HTTPS. Files that are neither video nor
   picture go to Downloads/From my phone with the mark of the internet, so Windows warns before it runs one.

   *Opening.* See 3.1.0-beta.9.

   *Server.* The worker is live; `packaging/release.py` bakes its address in (`SMC_CLOUD`). Beta.8 itself was built without it: the address had the name of the Windows user in it, and the script refuses that. Webhook addresses are checked
   without what stands after `?`.

   Checked with Edge as an iPhone: lists, star, play, save, pictures, text, files, a clip sent from the PC. Not checked: a
   real iPhone, a real second monitor, a gallery of hundreds of clips on a phone.

   **3.1.0-beta.9.**

   *Opening.* The window fades in where it stands (0.22 s) and its lines settle by 14 px. Nothing travels over the screen:
   the gleam and the window that opened by its width are gone, the user disliked both.

   *Pictures of any kind.* `added_pictures` and `picture_folders` in the settings; the files stay where they are. A picture
   opened in Explorer is a guest (`Page::guests`): the others of its folder are left and right of it, "Add to SMC" keeps it.
   png, jpg, jfif, webp, bmp. `Picture::open` turns a photo as the camera was held, and leaves what GDI+ does not know to
   WIC; `shots.rs` reads the same turn for the shape. `explorer.rs::offer_pictures` + `announce` put SMC under Default apps;
   only the user can choose it there, so the button opens that page. No .gif: only its first picture would be seen.

   *Paste.* `paste/<name>` is like `put/<name>`, and the PC has the file in its clipboard afterwards. The box of the page is
   a `contenteditable`, as iOS pastes pictures nowhere else. On the PC Ctrl+V is caught before the line for texts
   (`capture-key-pressed`); a picture without a file comes as PNG or DIB (`files::paste_picture`).

   *Into Photos.* Safari puts downloads into Files; `navigator.share` needs HTTPS. So Save starts the shortcut "SMC Save"
   (Get Contents of URL, Save to Photo Album), which the user makes once; the page explains it. With an iCloud link to that
   shortcut in `SHORTCUT` (`phone.rs`) it becomes one tap on "Add".

   *Logo.* Edge to edge and without the bright line; `smc-small.png` (plainer, 96 px) is for the sidebar.

   Checked with Edge as an iPhone: landscape in two sizes, pasted pictures and texts, the sheets for Photos; in the program:
   turned jpg, webp, adding, the opening. Not checked: the shortcut and pasting on a real iPhone, Ctrl+V of a picture on the
   PC in the running program (only its parts), the page Default apps.

   **3.1.0-beta.10.**
   *Keys when a game starts.* `recording.rs::greet` sees the game change in the state of the recorder, waits three seconds
   and shows a notice with `Message::keys` (`notice.rs`: rows below the words, each with its keys). A game that was left for
   less than 20 minutes is not greeted again. `game_hello` switches it off.

   *Pictures of this PC.* `find_pictures` (off at first): `shots.rs::look_through` reads Pictures, Screenshots, Downloads,
   Desktop and Videos\Captures, leaves out programs (`programs.rs`), small ones and those that are only in the cloud
   (reading them would download them), and calls all of them "Desktop". `smc-win/watch.rs` waits for new file names in every
   folder of the page, so nothing is asked again and again. Sizes are read once for each file (`size_once`). The page asks
   the disk for no small picture any more (`Page::made`), and a newer search ends an older one.

   *By game.* SMC's own folder comes first in `scan`: added by hand, it took the names of the games away.

   *Deleting.* One way out for both kinds of deleting (`shots_gone`): the next picture, or the page after the last guest.

   *Themes.* Five for each person, counted by the server and, before sending, by the app. Removing asks first, and stands
   on the card in the list too, as the theme itself may be deleted here already.

   *Phone page with a mouse.* `strip()`: dragging, wheel, arrows, also from right to left. "All" clears the game as well.

   *Settings.* A tab for pictures; the numbers of the tabs after it moved by one. New shortcuts without keys at first: last
   picture, draw on it, newest clip or picture to the phone.

   Checked in the running program and with Edge at the size of a PC. Not checked: the greeting inside a real game.

## 7. Quality gates

* `cargo test` and `cargo clippy -- -D warnings` clean on every change.
* Cross-checks against the Python implementation where numbers matter (theme colours already match byte for byte).
* A manual test sheet for what cannot be automated (capture, audio, multi-monitor, 125-150% DPI).

## 8. Not decided yet

* Player: libmpv (embed, scriptable, great decode) vs. continuing to embed MPC-HC.
* Whether `smc-obs` talks to OBS through `obws` (crate) or a small purpose-built client.

   **3.1.0-beta.11.**
   *Closed games.* `playing.rs` kept a closed game as `game()` for the 180 s in which a clip still gets its name. Now these
   are two things: `game()` ends with the next look (2 s) after the process is gone, or after 6 s without any window
   (`apps::has_window`; some games stay behind without one), and only `clip_name()` remembers. A game that was left is
   greeted again after 10 s. With Game Only nothing is seen while no game is in front; that is meant so.

   *Card with the keys.* A notice with `Message::keys` is wide, stands at the top in the middle and fades in: every shortcut
   as keys, the last one in the accent colour, what it does below. Discord shows its messages at the top right, over the old
   place. Every notice also goes to the front again each 0.4 s while it is there.

   *Community.* "super color" is gone from `themes.txt`, the schema and the server: nobody's app owned it, so nobody could
   take it back. The list may be empty.

   *Security, read through.* Phone page: off until wanted, 60 random bits in its address, no names from outside used as paths,
   uploads marked as from the internet, links only http(s). It is plain HTTP: who can listen in the same network can read along.
   Updates: https and SHA-256, but the hash comes from the same GitHub account as the file, and nothing is signed.

   **3.1.0-beta.12.**
   *White bar in full screen.* winit gives every window `WS_CAPTION` and covers it, and sets it again with every change. The
   window of the buttons has no frame of Windows 11 (`float`), so Windows painted the old title bar into it on some PCs.
   `screen.rs::bare` is a subclass that refuses that style and the painting. Made to appear on purpose with the old code, gone
   with the new one.

   *Card with the keys.* Top right again, where the user wants it: sign, game, the shortcut for the replay big and in the
   accent colour, three others below, keys at the right edge. Against Discord's messages there is only going to the front.

   *Print Screen and Win + Shift + S* (`windows_shots`, on at first; Settings, Pictures). `smc-win/snip.rs`: Windows does not
   let anybody register Win + Shift + S, so this is a keyboard hook, only while it is switched on. It swallows these two,
   passes all others on, and is gone while the user records a shortcut. A combination given to something else stays there.

   *License.* GPL-3.0-only (before: only "MIT" in Cargo.toml and no file), because the audio plugin is linked to OBS.

   **3.1.0-beta.13.**
   *Print Screen and Win + Shift + S* each have a choice of their own (`print_key`, `snip_key`: area, screen, windows) in
   Settings, Pictures; at first a part and the whole screen. If the user gives one of the two to any other shortcut, that
   comes first and Windows does not hear it either (`Options::snip`). Texts that name a key for screenshots ask
   `draft.rs::shot_keys`.

   **3.2.0.** The finished version of everything from 3.1.0-beta.1 to beta.13; there is no 3.1.0.
