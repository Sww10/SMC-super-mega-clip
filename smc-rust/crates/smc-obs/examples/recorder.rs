//! cargo run -p smc-obs --example recorder -- ../_engine/obs 30
//!
//! Runs the bundled OBS hidden with a 30 s replay buffer. Enter = save a replay, q + Enter = quit.
//! Close SMC first. Clips go to the folder set in the OBS profile (your normal clips folder).

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use smc_obs::engine::{Engine, EngineConfig};
    use smc_obs::replay::ReplayService;
    use std::sync::mpsc::{channel, TryRecvError};
    use std::time::{Duration, Instant};

    let root = std::env::args_os().nth(1).unwrap_or_else(|| "../_engine/obs".into());
    let seconds: u32 = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(30);

    let engine = Engine::start(&EngineConfig::new(std::path::absolute(root)?))?;
    println!("OBS started (PID {}), loading...", engine.pid());
    let mut obs = engine.connect(Duration::from_secs(40))?;
    println!("replay buffer {seconds} s: {:?}", obs.ensure_replay_length(seconds, 10_000)?);
    println!("Enter = save a replay, q + Enter = quit");

    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            if line.trim() == "q" || tx.send(()).is_err() {
                return;
            }
        }
    });
    let clock = Instant::now();
    let mut service = ReplayService::new();
    loop {
        match rx.try_recv() {
            Ok(()) => service.press(seconds),
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => break,
        }
        if let Err(e) = service.tick(&mut obs, clock.elapsed().as_millis() as u64) {
            println!("not saved: {e}");
        }
        if let Some(saved) = obs.next_event(Duration::from_millis(50))?.and_then(|e| service.on_event(&e)) {
            println!("saved {}", saved.path);
        }
    }
    println!("OBS closed cleanly: {}", engine.stop(Some(obs), Duration::from_secs(10)));
    Ok(())
}

#[cfg(not(windows))]
fn main() {}
