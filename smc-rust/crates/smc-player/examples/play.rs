//! cargo run --release -p smc-player --example play -- <clip>
//!
//! Plays a clip silently in a small window and checks the clock, jumps, steps, speed and the end.

use std::time::{Duration, Instant};

use smc_player::{Player, View};
use windows::core::w;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, PeekMessageW, MSG, PM_REMOVE, WS_CLIPCHILDREN, WS_EX_NOACTIVATE,
    WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

fn pump(time: f64) {
    let end = Instant::now() + Duration::from_secs_f64(time);
    while Instant::now() < end {
        let mut m = MSG::default();
        // SAFETY: the usual message loop.
        unsafe {
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&m);
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn wait(p: &Player) -> f64 {
    let t = Instant::now();
    while !p.ready() {
        if let Some(e) = p.problem() {
            panic!("{e}");
        }
        assert!(t.elapsed() < Duration::from_secs(5), "nothing came");
        pump(0.002);
    }
    t.elapsed().as_secs_f64() * 1000.0
}

fn main() {
    let file = std::path::absolute(std::env::args().nth(1).expect("clip?")).unwrap();
    // SAFETY: a plain window, destroyed at the end.
    let window = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_NOACTIVATE, w!("STATIC"), None, WS_POPUP | WS_VISIBLE | WS_CLIPCHILDREN, 40, 40, 960,
            540, None, None, None, None,
        )
        .unwrap()
    };
    let p = Player::open(window.0 as isize, &file, 0.0, smc_media::Tools::locate(std::path::Path::new("."))).unwrap();
    p.set_volume(0.0);
    p.place(0, 0, 960, 540, 0);
    p.show(true);
    println!("first picture after {:.0} ms; {:?}, {:.2} s", wait(&p), p.picture(), p.duration());
    for to in [10.0, 25.3, 3.2, 3.4] {
        p.seek(to);
        let ms = wait(&p);
        println!("jump to {to}: {ms:.0} ms, picture of {:.3}", p.shown());
        assert!(p.shown() <= to + 0.001 && to - p.shown() < 0.05, "wrong picture");
    }
    let before = p.shown();
    p.step(1);
    wait(&p);
    let forward = p.shown();
    p.step(-1);
    wait(&p);
    println!("step: {before:.4} -> {forward:.4} -> {:.4}", p.shown());
    assert!(forward > before && (p.shown() - before).abs() < 0.001);
    for speed in [1.0, 2.0, 0.5] {
        p.set_speed(speed);
        p.seek(5.0);
        p.play(true);
        pump(0.5);
        let (a, t) = (p.position(), Instant::now());
        let mut pictures = std::collections::BTreeSet::new();
        let mut worst: f64 = 0.0;
        while t.elapsed() < Duration::from_secs(2) {
            pump(0.002);
            let s = p.shown();
            pictures.insert((s * 10_000.0) as i64);
            worst = worst.max((p.position() - s).abs());
        }
        let real = (p.position() - a) / t.elapsed().as_secs_f64();
        println!("speed {speed}: really {real:.3}, {} pictures in 2 s, at most {:.0} ms off", pictures.len(), worst * 1000.0);
        assert!((real - speed).abs() < 0.04 * speed, "the clock is off");
        p.play(false);
    }
    p.set_view(View { zoom: 2.0, x: 1.0, y: 0.0 });
    p.place(100, 50, 700, 300, 0);
    p.set_speed(1.0);
    p.seek(p.duration() - 0.7);
    p.play(true);
    pump(1.5);
    println!("end: {:.3} of {:.3}, playing: {}", p.position(), p.duration(), p.playing());
    assert!(!p.playing() && p.position() == p.duration());
    p.play(true);
    pump(0.5);
    assert!(p.playing() && p.position() < 1.0, "starts again from the beginning");
    let t = Instant::now();
    drop(p);
    println!("closed in {} ms", t.elapsed().as_millis());
    let other = file.with_extension("moved");
    std::fs::rename(&file, &other).and_then(|()| std::fs::rename(&other, &file)).expect("the file is free again");
    // SAFETY: our own window.
    unsafe { DestroyWindow(window) }.unwrap();
}
