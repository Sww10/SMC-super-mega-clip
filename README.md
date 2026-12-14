<p align="center"><img src="assets/smc.png" width="128" alt="SMC"></p>

# SMC: Super Mega Clip

**Press a key, and the last minutes of your game are saved as a clip.**
SMC records in the background while you play, sorts your clips by game, and lets you cut, mix and share them without opening another program. Free, for Windows.

[**⬇ Download SMC**](https://github.com/Sww10/SMC-super-mega-clip/releases/latest) · [What is new](https://github.com/Sww10/SMC-super-mega-clip/releases) · [Report a problem](https://github.com/Sww10/SMC-super-mega-clip/issues) · [Support SMC ♥](https://creators.sa/engosama)

## What it does

### 🎮 Record
- **Instant Replay.** Keeps the last part of your play ready. Five buttons from 30 seconds to 10 minutes, each with its own key; change or remove them as you like, up to 20 minutes and more. SMC only keeps what your longest button needs.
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
- Deleted something by mistake? **Undo**, or bring it back from the **Bin**. Or let SMC delete forever, if you prefer.
- **Lists** for your clips: TikTok, Friends, whatever you like. Right-click a clip to put it in, and pin the lists you use most right into that menu.
- **Add clips** that are on your PC already: SMC finds them, sorted by where they come from.

### 📸 Screenshots
- One key takes the whole screen. Another lets you choose a part: drag it, move it, resize it, or click a window. Nothing is taken until you confirm.
- Each one is named after the game and the time, and copied, so you can paste it at once.
- Works while you watch a clip, too.
- **Draw on it:** pen, brush, marker, neon, rainbow and more, arrows, words, and a tool that hides names. Draw a circle, hold still, and it becomes a perfect one. Lines, triangles and squares too. Choose what you drew, move it, turn it, make it bigger. Mix your own colors and keep them in the bar.
- All of them are in the Gallery, sorted by day, with favorites and an album for every game. Zoom with the wheel, swipe to the next one, pull a picture down to close it.

### 🔗 Share
- **To your phone:** read a code once with the camera and put the page on your home screen. All your clips are there, with your games, lists and favorites: tap to watch, and save what you like. Everything stays inside your own network, at the full speed of your Wi-Fi.
- **Phone link:** send texts, links, pictures and files between phone and PC in both directions; pasting is enough. What you paste on the phone is ready for Ctrl+V on the PC; a text you copy on the PC is one tap away on the phone, if you switch that on.
- **All your pictures:** add pictures and whole folders, draw on them, sort them and send them, or let SMC find the ones on your PC by itself (downloads, gallery, screenshots of Windows) and open them.
- Copy a clip and paste it anywhere with Ctrl+V.
- Get a link, or post straight to your own Discord channel. Long clips are shrunk to fit.
- Copy new clips to your Google Drive, OneDrive or Dropbox folder by itself.

### ⚙ And also
- Global shortcuts that work inside games, with mouse buttons too.
- **Screen time:** every day hour by hour with its story and the clips you made, weeks, months, limits, a word when it is time for a break, and your week as a card every Sunday. Kept only on your PC.
- Five themes, dark and light, **or make your own:** every color, pages and sidebar with several colors, a mixer, and "Surprise me". SMC keeps the words readable.
- **Community themes:** take one with a click, rate it, and publish yours with another (up to five, and you can take each one back).
- Updates from inside the app, only when you say so.
- SMC's own recording engine: a fraction of the memory, with the encoder of your NVIDIA, AMD or Intel card (H.264, HEVC, AV1).
- Found a problem, or have an idea? Write it inside SMC, and the answer comes back to you there.

## Install

1. Download **`SMC_Setup.exe`** from the [latest release](https://github.com/Sww10/SMC-super-mega-clip/releases/latest).
2. Run it. No administrator rights and nothing else to install.
3. A short setup asks for your look, quality, shortcuts and clips folder, and a tour shows you around.

> Windows may say "Windows protected your PC", because SMC is not signed with a paid certificate. Choose **More info**, then **Run anyway**.

**You need:** Windows 10 (version 2004 or newer) or Windows 11, 64-bit. SMC records with the encoder of your NVIDIA, AMD or Intel card, so your game hardly notices. Without one, the processor does the work.

## First steps

| Press | What happens |
|---|---|
| **Alt + Z** | Open or close SMC |
| **Alt + 1** to **Alt + 5** | Save the last 0:30, 1:00, 2:00, 5:00 or 10:00 |
| **Alt + R** | Start or stop recording |
| **Alt + M** | Mark this moment with a ★ |
| **Alt + X** | Screenshot of the whole screen |
| **Alt + C** | Screenshot of a part you choose |

All of them can be changed in **Settings → Shortcuts**.

## Coming from SMC 2?

SMC 3 is written from scratch, and replaces version 2 by itself. Your clips stay exactly where they are, and SMC remembers your folders and favorites. Everything else starts fresh, so the setup runs once more.

## Privacy

SMC has no account and no ads, and it does not track you. Clips leave your PC only when you share them (to your phone they stay inside your own network), or when you turn on copying to your cloud folder. A report is sent only when you press Send, and you see what is in it first. A rating of a theme goes out with a random number, not with your name.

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

## License

SMC is free software under the [GNU General Public License, version 3](LICENSE). You may use, study, change and share it. Who shares a changed version has to share its source code under the same license.
