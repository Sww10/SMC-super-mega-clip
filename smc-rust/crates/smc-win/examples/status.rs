//! cargo run -p smc-win --example status
//! Read-only: how this PC is set up for SMC right now (autostart, Explorer menu, DPI).

use smc_win::{autostart::Autostart, dpi, explorer::ExplorerMenu};

fn main() {
    let a = Autostart::default();
    println!("start with Windows: {:?}  {}", a.state(), a.command().unwrap_or_default());
    println!("Explorer menu:      {}", ExplorerMenu::default().command().unwrap_or_else(|| "not registered".into()));
    println!("per-monitor DPI:    {}, main monitor at {:.0} %", dpi::enable(), dpi::system_scale() * 100.0);
}
