//! cargo run -p smc-win --example ptt -- mouse5
//! Hold the key to "talk". Ctrl+C to quit.

use std::sync::mpsc::channel;

use smc_core::hotkey::Hotkey;
use smc_win::keys::PushToTalk;

fn main() -> std::io::Result<()> {
    let name = std::env::args().nth(1).unwrap_or_else(|| "mouse4".into());
    let Some(hk) = Hotkey::parse(&name) else {
        println!("\"{name}\" is not a valid shortcut");
        return Ok(());
    };
    println!("Hold {hk} to talk. Ctrl+C to quit.");
    let (tx, rx) = channel();
    let _ptt = PushToTalk::start(hk, tx)?;
    for talking in rx {
        println!("{}", if talking { "MIC ON" } else { "mic off" });
    }
    Ok(())
}
