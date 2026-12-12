//! cargo run -p smc-win --example tray -- ../assets/smc.ico
//! Puts an icon next to the clock (maybe behind the ^ arrow). Left click = bold item.

use std::sync::mpsc::channel;

use smc_win::{MenuItem, Tray};

fn main() -> std::io::Result<()> {
    smc_win::dpi::enable();
    let icon = std::env::args_os().nth(1).map(Into::into);
    let (tx, rx) = channel();
    let menu = vec![
        MenuItem::default(1, "Open SMC"),
        MenuItem::action(2, "Save Replay"),
        MenuItem::Separator,
        MenuItem::action(3, "خروج / Exit"),
    ];
    let tray = Tray::start(icon, "SMC Rust (test)", menu, tx)?;
    println!("Icon is up. Choose Exit in its menu to quit.");
    for (n, id) in rx.into_iter().enumerate() {
        println!("menu item {id}");
        tray.set_tooltip(&format!("SMC Rust (test): {} clicks", n + 1));
        if id == 3 {
            break;
        }
    }
    Ok(())
}
