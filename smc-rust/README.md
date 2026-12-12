# SMC (Rust)

A ground-up rewrite of Super Mega Clip in Rust. Not a port: the Python app (SMC 2, in this
repository up to commit `58bab18`) is the
reference for *what* users need and *what went wrong*, this is the clean-sheet *how*.

* Design and decisions: [ARCHITECTURE.md](ARCHITECTURE.md)
* Today: `smc-core` (rules), `smc-json`, `smc-store` (settings, statistics), `smc-media` (ffmpeg), `smc-obs` (OBS process + websocket), `smc-audio` (audio plugin control), `smc-win` (hotkeys, push-to-talk, microphones, tray, autostart, Explorer menu, DPI, PC info), `smc-player` (playback), `smc-share` (links, Discord, cloud folders), `smc-ui` (the window, gallery, player, sharing, settings, statistics, Welcome Setup, tray). Tests pass, clippy clean. External dependencies: Microsoft's `windows` crates in `smc-win`, `smc-obs` and `smc-player`, Slint in `smc-ui` (needs Rust 1.95).

```
cargo test            # run the rules (needs ffmpeg + ffprobe on PATH, or the cut tests skip themselves)
cargo clippy
```

`cargo test` skips two tests that press (harmless) keys and open a menu on screen. Run them with
`cargo test -p smc-win -- --ignored --test-threads=1`.

The recorder against the real OBS (about 40 s, close SMC first; works on a temporary copy of `_engine/obs`,
records the screen meanwhile and deletes everything afterwards):

```
cargo test -p smc-obs --test real_obs -- --ignored --nocapture
cargo run -p smc-obs --example recorder -- ../_engine/obs 30     # by hand; saves into your real clips folder
```

Try the Windows parts by hand:

```
cargo run -p smc-win --example hotkeys -- alt+f9 mouse3 mouse4 mouse5
cargo run -p smc-win --example ptt -- mouse5
cargo run -p smc-win --example mics
cargo run -p smc-win --example tray -- ../assets/smc.ico
cargo run -p smc-win --example status
```

Check playback with a clip of at least 26 s (plays silently in a small window for about 15 s):

```
cargo run --release -p smc-player --example play -- <clip>
```

`smc-recorder` combines them. Its test with the real OBS (about 40 s, records the screen, SMC closed):

```
cargo test -p smc-recorder --test real -- --ignored --nocapture
```

The app itself, with its own settings in `%LOCALAPPDATA%\SMC\v3` (or `--data <folder>`):

```
cargo run --release -p smc-ui
cargo run -p smc-ui --example shots -- <output folder> [folder with clips]   # a picture of every page
```

The Gallery prototype (Slint, throwaway, own workspace). Give it a folder of
pictures to use as thumbnails. `SLINT_BACKEND=winit-software` draws with the CPU, `winit-femtovg` with the GPU.
Measurements are in ARCHITECTURE.md, section 4:

```
cd prototypes/gallery
cargo run --release -- <folder of pictures>
```

Build output goes to `C:/smc_build/rust-target` (see `.cargo/config.toml`), so OneDrive does not sync it.

## Making a release

```
python packaging/release.py            # a beta, installed beside the normal SMC
python packaging/release.py --final    # replaces the Python version
```

Change `version` in `Cargo.toml` first. Upload `SMC_Setup.exe` (and `SMC_Release.zip`) to a GitHub release, and only then
publish the new `version.json`: it holds the fingerprint of exactly this installer.
