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
    smc-recorder runs OBS + shortcuts + game detection + clip finishing, without a window  [DONE, 7 tests + 1 opt-in]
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

**Recording** stays on OBS (embedded, headless, websocket v5): it is the best capture path on
Windows (Game Capture, NVENC, WASAPI). We keep it, wrapped by `smc-obs`.

**Audio** keeps the native plugin (4 tracks: Game, Discord, Mic, Other; per-process loopback).
The control file protocol is unchanged (`mic=default|off|<endpoint id>`), so the existing DLL
keeps working and can be replaced by a Rust plugin later.

**Replay engine v2 (research).** OBS rewrites its whole buffer on every save. A segment ring
(record rolling 1-2 s `.ts`/fMP4 segments to disk, keep N, concatenate the last X on demand)
makes a save a cheap stream-copy concat of the last X seconds, exact to the keyframe, with no big
RAM buffer. This is the single biggest performance win available; it needs a prototype and a
disk-wear budget before it replaces OBS's buffer.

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

   **Beta 11.** `smc-win/bin.rs` reads Windows' Recycle Bin (`$I` / `$R` files); the page "Deleted" shows only clips of
   the folders SMC knows. A message can carry an action (`Press::Open`, `Press::Undo`).
   `feedback.rs`: reports and the one-time rating go to a Discord webhook. `release.py` reads it from
   `C:/smc_build/reports.txt` and puts it scrambled into the program. It is not secret from somebody determined: if it
   is misused, make a new one and release again. Without it, GitHub's "new issue" page opens. The report page shows all
   that is sent; the Windows user's name is cut out of paths.
   **3.0.1.** Clips of other recorders (Medal: HEVC or AV1) need decoders that many PCs lack. When Windows can not open
   a clip, `smc-player/pipe.rs` takes the pictures from the bundled FFmpeg (at most 1440p60, one process per jump); the
   sound still comes from Windows. `SMC_PLAY_WITH_FFMPEG=1` forces this way in a debug build.

   `python.rs` replaces the Python version: it keeps clip folders and favorites, deletes only files it knows by name, and
   does nothing in a beta. `zip_url` in the manifest is empty, so the Python updater takes the installer (it starts SMC
   afterwards, because Python installs silently). The finished version also removes the beta.
   "Remove SMC" runs the uninstaller with `/CLEAN=1`, which also deletes `%LOCALAPPDATA%\SMC\v3`, never `Clips`.
   `iscc /DTry` makes an installer with its own name and data, to try it beside a real SMC.

8. **M7**: feature parity checklist signed off against the Python app, then ship as v3.

**Verified on real Windows (2026-12-12):** M0-M2 build and pass on Windows 11 with Rust 1.100.1
(MSVC) and FFmpeg 9.1: the exact-cut tests ran against real ffmpeg, and the `share_mode(0)` lock
check was tested against files held open for writing.

## 7. Quality gates

* `cargo test` and `cargo clippy -- -D warnings` clean on every change.
* Cross-checks against the Python implementation where numbers matter (theme colours already match byte for byte).
* A manual test sheet for what cannot be automated (capture, audio, multi-monitor, 125-150% DPI).

## 8. Not decided yet

* Player: libmpv (embed, scriptable, great decode) vs. continuing to embed MPC-HC.
* Whether `smc-obs` talks to OBS through `obws` (crate) or a small purpose-built client.
