//! Record the first monitor for a while, then save the end of it, and tell what that took:
//! `cargo run --release -p smc-engine --example trial -- C:\trial 60 30 game.exe`
//! The last word is the program for the first track. `nomic` after it leaves the microphone out, `later` finds the game in the middle,
//! `record` writes a plain recording of all of it beside the replay, `switch` shows the second monitor in the middle.
//! `hevc`, `av1`, `windows` (not the driver of NVIDIA), `ffmpeg` and `processor` choose the encoder,
//! `clean` takes the noise out of the microphone, `part` shows only the place of the example `flash`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use smc_audio::ControlConfig;
use smc_core::config::MicDevice;
use smc_engine::{Codec, Through};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let number = |i: usize, d: u32| args.get(i).and_then(|a| a.parse().ok()).unwrap_or(d);
    let dir = PathBuf::from(args.first().expect("a folder"));
    let (run, save) = (number(1, 60), number(2, 30));
    let monitors = smc_win::monitor::all();
    let monitor = monitors.iter().find(|m| (m.x, m.y) == (0, 0)).or(monitors.first()).expect("a monitor").clone();
    let word = |w: &str| args.iter().any(|a| a == w);
    let video = smc_engine::Video {
        width: 1920,
        height: 1080,
        fps: 60,
        bits: 18_000_000,
        key_every: 60,
        pointer: true,
        sound_bits: 192_000,
        codec: if word("hevc") { Codec::Hevc } else if word("av1") { Codec::Av1 } else { Codec::H264 },
        clean_mic: word("clean"),
        through: if word("windows") { Through::Windows } else if word("ffmpeg") { Through::Ffmpeg } else if word("processor") { Through::Processor } else { Through::Best },
    };
    // `later`: the game is known only after half of the time.
    let later = args.iter().any(|a| a == "later");
    let hears = ControlConfig {
        game_exe: args.get(3).cloned().unwrap_or_default(),
        mic: if args.iter().any(|a| a == "nomic") { MicDevice::Off } else { MicDevice::Default },
        ..Default::default()
    };
    let unknown = ControlConfig { game_exe: String::new(), ..hears.clone() };
    let first = if later { unknown } else { hears.clone() };
    let e = smc_engine::Engine::start(monitor, video, first, &dir.join("replay"), run, Path::new("ffmpeg")).expect("the engine");
    println!("{:?}", e.found());
    println!("process {}", std::process::id());
    let recording = args.iter().any(|a| a == "record").then(|| e.record(Path::new("ffmpeg"), &dir.join("recording.mp4")).expect("a recording"));
    if word("part") {
        e.show(smc_engine::View::Part([100, 100, 640, 360]));
    }
    let start = Instant::now();
    let mut second = monitors.iter().find(|m| (m.x, m.y) != (0, 0)).filter(|_| args.iter().any(|a| a == "switch")).cloned();
    let mut first = second.is_some().then(|| monitors.iter().find(|m| (m.x, m.y) == (0, 0)).cloned()).flatten();
    while start.elapsed() < Duration::from_secs(run.into()) {
        std::thread::sleep(Duration::from_millis(500));
        if start.elapsed() > Duration::from_secs(run.into()) / 2 {
            e.hear(hears.clone());
        }
        if let Some(m) = second.take_if(|_| start.elapsed() > Duration::from_secs(run.into()) / 3) {
            e.look_at(m);
        }
        if let Some(m) = first.take_if(|_| start.elapsed() > Duration::from_secs(run.into()) * 2 / 3) {
            e.look_at(m);
        }
        if let Some(p) = e.problem() {
            return println!("stopped: {p}");
        }
    }
    if let Some((x, y)) = smc_win::monitor::mouse() {
        println!("the mouse is at {x} {y}");
    }
    println!("{:?}", e.health());
    let f = &e.figures;
    let n = |v: &AtomicU64| v.load(Ordering::Relaxed);
    println!("{} pictures, {} new, {} late, {} MB on the disk", n(&f.pictures), n(&f.new), n(&f.late), e.bytes_on_disk() >> 20);
    let start = Instant::now();
    match e.take(save).and_then(|t| t.write(Path::new("ffmpeg"), &dir.join("clip.mp4"))) {
        Ok(()) => println!("saved after {:.2} s", start.elapsed().as_secs_f32()),
        Err(p) => println!("not saved: {p}"),
    }
    if let Some(r) = recording {
        let start = Instant::now();
        println!("recording {:?} after {:.2} s", r.finish(), start.elapsed().as_secs_f32());
    }
}
