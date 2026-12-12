//! cargo run -p smc-win --example mics
//! Lists the microphones as the settings page will, then follows plugging / unplugging
//! (Ctrl+C to quit). With `--once` it lists them and exits.

use std::time::Duration;

use smc_audio::mic::labels;
use smc_win::WasapiMics;

fn main() -> smc_win::Result<()> {
    let once = std::env::args().any(|a| a == "--once");
    let mut last = None;
    loop {
        let mics = WasapiMics.try_list()?;
        if last.as_ref() != Some(&mics) {
            let default = WasapiMics.default_id();
            println!("--- {} active microphone(s), * = system default", mics.len());
            for m in &mics {
                println!("{} {}\n    {}", if Some(&m.id) == default.as_ref() { "*" } else { " " }, m.name, m.id);
            }
            println!("dropdown: {:?}", labels(&mics));
            last = Some(mics);
        }
        if once {
            return Ok(());
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}
