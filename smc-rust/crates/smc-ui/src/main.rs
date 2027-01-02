//! smc [--data <folder>] [--minimized] [video]
//!
//! Default data folder: %LOCALAPPDATA%\SMC\v3.
//!
//! For the installer: `--quit` ends the running copy and waits for it, `--unregister` removes
//! SMC from the start of Windows and from the menu of videos.
#![windows_subsystem = "windows"]

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::time::Duration;

use smc_win::single::{self, SingleInstance};

/// A long recording is finished before SMC ends.
const QUIT_SECONDS: u32 = 60;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let (mut data, mut hidden, mut quit, mut no_elevate, mut wait_pid, mut video) =
        (None, false, false, false, None::<u32>, None);
    while let Some(a) = args.next() {
        match a.to_str() {
            Some("--data") => data = Some(args.next().map(PathBuf::from).ok_or("--data needs a folder")?),
            Some("--minimized") => hidden = true,
            Some("--quit") => quit = true,
            Some("--no-elevate") => no_elevate = true,
            Some("--wait-pid") => {
                wait_pid = args.next().and_then(|v| v.to_str()?.parse::<u32>().ok());
            }
            Some("--unregister") => {
                smc_ui::remove_from_windows();
                return Ok(());
            }
            _ => video = Some(PathBuf::from(a)).filter(|p| p.is_file()),
        }
    }
    if let Some(pid) = wait_pid {
        smc_win::admin::wait_for_pid(pid, Duration::from_secs(15));
    }
    let usual = data.is_none();
    let data = match data {
        Some(d) => std::path::absolute(d)?,
        None => PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not set")?).join("SMC").join("v3"),
    };
    // One copy per data folder.
    let mut name = DefaultHasher::new();
    data.hash(&mut name);
    let name = format!("SMC-v3-{:x}", name.finish());
    let quit_name = format!("{name}-quit");
    if quit {
        if single::ask(&quit_name) {
            for _ in 0..QUIT_SECONDS * 5 {
                if !single::is_running(&name) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }
        return Ok(());
    }
    if let Some(v) = &video {
        smc_ui::want_video(&data, v);
    }
    // If no instance is running yet and the user opted into administrator mode, relaunch elevated
    // before claiming SingleInstance. If UAC is cancelled, continue normally so SMC still opens.
    if !no_elevate && !smc_win::admin::is_elevated() && !single::is_running(&name) {
        let loaded = smc_store::Settings::load(&data.join("settings.json"));
        if loaded.settings.run_as_admin {
            let mut forward = vec!["--no-elevate".to_string()];
            if !usual {
                forward.push(format!("--data \"{}\"", data.to_string_lossy()));
            }
            if hidden {
                forward.push("--minimized".to_string());
            }
            if let Some(v) = &video {
                forward.push(format!("\"{}\"", v.to_string_lossy()));
            }
            let exe = std::env::current_exe().unwrap_or_default();
            if smc_win::admin::relaunch_elevated(&exe.to_string_lossy(), &forward.join(" ")) {
                return Ok(());
            }
        }
    }
    let Some(_only) = SingleInstance::claim(&name, smc_ui::show_from_anywhere)? else {
        return Ok(()); // the running copy comes to the front
    };
    let _quit = SingleInstance::claim(&quit_name, smc_ui::quit_from_anywhere)?;
    smc_ui::note_crashes(&data);
    if usual {
        smc_ui::replace_python(&data);
    }
    smc_ui::choose_renderer()?;
    let app = smc_ui::App::new(data.join("settings.json"))?;
    app.start_services();
    app.run(hidden && video.is_none())?;
    Ok(())
}
