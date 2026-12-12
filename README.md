<p align="center"><img src="assets/smc.ico" width="96" alt="SMC"></p>

# SMC: Super Mega Clip

**Press a key, and the last minutes of your game are saved as a clip.**
SMC records in the background while you play, sorts your clips by game, and lets you cut, mix and share them without opening another program. Free, for Windows.

[**⬇ Download SMC**](https://github.com/Sww10/SMC-super-mega-clip/releases/latest) · [What is new](https://github.com/Sww10/SMC-super-mega-clip/releases) · [Report a problem](https://github.com/Sww10/SMC-super-mega-clip/issues) · [Support SMC ♥](https://creators.sa/engosama)

## What it does

### 🎮 Record
- **Instant Replay.** Keeps the last part of your play ready. Up to 5 buttons, each with its own length and key: for example 30 seconds, 1 minute and 10 minutes.
- **Full recordings** with one key.
- **Smart Auto** records the game when one is open and your screen otherwise. Or choose Full Screen or Game Only.
- **Follows your mouse** between monitors, if you want it to.
- **Mark a moment** with a ★ while you play, and find it later in the clip.
- **Quality that fits your PC:** from 720p 30 fps to 4K 120 fps. SMC recommends a setting for your graphics card.

### 🎧 Four separate sound tracks
Game, Discord, microphone and everything else are recorded apart. Make your friends quieter or mute yourself **after** the recording. Push-to-talk and noise reduction are built in.

### 🎬 Gallery and editor
- Clips sorted by game and month, with a live preview when the mouse rests on one.
- A player with a timeline, highlights, full screen and a small always-on-top window.
- Cut out several parts at once and join them, or change the sound of each track.
- Deleted something by mistake? **Undo**, or bring it back from **Deleted**.

### 🔗 Share
- Copy a clip and paste it anywhere with Ctrl+V.
- Get a link, or post straight to your own Discord channel. Long clips are shrunk to fit.
- Copy new clips to your Google Drive, OneDrive or Dropbox folder by itself.

### ⚙ And also
- Global shortcuts that work inside games, with mouse buttons too.
- Time spent on your PC and in each game, kept only on your PC.
- Five colour themes.
- Updates from inside the app, only when you say so.

## Install

1. Download **`SMC_Setup.exe`** from the [latest release](https://github.com/Sww10/SMC-super-mega-clip/releases/latest).
2. Run it. No administrator rights and nothing else to install.
3. A short setup asks for your colour, quality, shortcuts and clips folder.

> Windows may say "Windows protected your PC", because SMC is not signed with a paid certificate. Choose **More info**, then **Run anyway**.

**You need:** Windows 10 (version 2004 or newer) or Windows 11, 64-bit. An NVIDIA card is recommended, because it records with almost no effect on your game. Without one, the processor does the work.

## First steps

| Press | What happens |
|---|---|
| **Alt + Z** | Open or close SMC |
| **Alt + S** | Save the last minute |
| **Alt + R** | Start or stop recording |
| **Alt + M** | Mark this moment with a ★ |

All of them can be changed in **Settings → Shortcuts**.

## Coming from SMC 2?

SMC 3 is written from scratch, and replaces version 2 by itself. Your clips stay exactly where they are, and SMC remembers your folders and favorites. Everything else starts fresh, so the setup runs once more.

## Privacy

SMC has no account and no ads, and it does not track you. Clips leave your PC only when you share them, or when you turn on copying to your cloud folder. A report is sent only when you press Send, and you see what is in it first.

## Help and ideas

In the app, press **Report a problem** at the bottom left. You can also open an [issue](https://github.com/Sww10/SMC-super-mega-clip/issues) here.

If you like SMC, you can [support its development ♥](https://creators.sa/engosama).

## Remove

**Settings → About → Remove SMC completely** deletes the program and everything it keeps. Your clips stay.

## The code

* [`smc-rust`](smc-rust): the program, written in Rust. Start with its [README](smc-rust/README.md) and [ARCHITECTURE](smc-rust/ARCHITECTURE.md).
* [`native`](native): the OBS plugin in C++ that records every sound on its own track.

## Made with

[OBS Studio](https://github.com/obsproject/obs-studio) (GPL-2.0) records, [FFmpeg](https://ffmpeg.org) (GPL-3.0) cuts and converts, and [Slint](https://slint.dev) draws the window. Their licenses come with the app.
