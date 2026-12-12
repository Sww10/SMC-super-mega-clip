//! cargo run -p smc-win --example hotkeys -- alt+f9 mouse4 ctrl+mouse5
//! Type `p` + Enter to pause / resume, `q` + Enter to quit.

use std::sync::mpsc::channel;

use smc_core::hotkey::Hotkey;
use smc_win::HotkeyManager;

fn main() -> std::io::Result<()> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        args = ["alt+f9", "mouse3", "mouse4", "mouse5"].map(String::from).to_vec();
    }
    let mut keys = vec![];
    for a in &args {
        match Hotkey::parse(a) {
            Some(hk) => keys.push((keys.len() as u32, hk)),
            None => println!("skipping \"{a}\": not a valid shortcut"),
        }
    }
    let (tx, rx) = channel();
    let manager = HotkeyManager::start(tx)?;
    for ((_, hk), how) in keys.iter().zip(manager.set(keys.clone())) {
        println!("{hk}: {how:?}");
    }
    println!("Press them anywhere. p + Enter = pause/resume, q + Enter = quit.");
    std::thread::spawn(move || {
        for (n, id) in rx.into_iter().enumerate() {
            println!("#{} pressed: {}", n + 1, keys[id as usize].1);
        }
    });
    let mut paused = false;
    for line in std::io::stdin().lines() {
        match line?.trim() {
            "p" if paused => {
                println!("resumed: {:?}", manager.resume());
                paused = false;
            }
            "p" => {
                manager.pause();
                println!("paused");
                paused = true;
            }
            "q" => break,
            _ => {}
        }
    }
    Ok(())
}
