//! Administrator elevation and silent elevated autostart (via Windows Task Scheduler).
//!
//! When a game runs as administrator, Windows UIPI hides polled key state (`GetAsyncKeyState`)
//! and low-level keyboard hooks from non-elevated programs. Running SMC elevated resolves this,
//! and a Task Scheduler logon task with `HighestAvailable` lets it start elevated at sign-in
//! without showing a UAC prompt.

use std::os::windows::process::CommandExt;
use std::process::Command;
use std::time::Duration;

use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, WaitForSingleObject, PROCESS_SYNCHRONIZE,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNORMAL};

/// Task Scheduler name; matches `autostart::VALUE_NAME`.
pub const TASK_NAME: &str = "SMCOverlay";

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// True when this process runs with an elevated (administrator) token.
pub fn is_elevated() -> bool {
    // SAFETY: plain Win32 token query on the current process pseudo-handle.
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some((&raw mut elevation).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

/// Start `exe` elevated (shows the Windows UAC prompt). Returns `false` if the user cancels UAC
/// or Windows refuses to launch it.
pub fn relaunch_elevated(exe: &str, args: &str) -> bool {
    let exe = HSTRING::from(exe);
    let args = HSTRING::from(args);
    // SAFETY: all string pointers live across the call; return > 32 means success per Win32 docs.
    let res = unsafe { ShellExecuteW(None, w!("runas"), &exe, &args, None, SW_SHOWNORMAL) };
    (res.0 as isize) > 32
}

/// Wait until process `pid` exits, or until `timeout` elapses.
pub fn wait_for_pid(pid: u32, timeout: Duration) {
    if pid == 0 || pid == std::process::id() {
        return;
    }
    // SAFETY: opens the handle only for synchronization and always closes it.
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            let ms = timeout.as_millis().min(u32::MAX as u128) as u32;
            let _ = WaitForSingleObject(h, ms);
            let _ = CloseHandle(h);
        }
    }
}

/// Register a Task Scheduler logon task that starts `exe --minimized` with highest privileges
/// (no UAC prompt at sign-in). Requires the current process to be elevated.
pub fn enable_elevated_autostart(exe: &str) -> std::io::Result<()> {
    let xml = task_xml(exe);
    let path = std::env::temp_dir().join(format!("smc-task-{}.xml", std::process::id()));
    write_utf16_le_bom(&path, &xml)?;
    let out = Command::new("schtasks.exe")
        .args(["/Create", "/TN", TASK_NAME, "/XML"])
        .arg(&path)
        .arg("/F")
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    let _ = std::fs::remove_file(&path);
    let out = out?;
    if out.status.success() {
        Ok(())
    } else {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let fallback = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Err(std::io::Error::other(if msg.is_empty() { fallback } else { msg }))
    }
}

/// Remove the elevated logon task if it exists.
pub fn disable_elevated_autostart() -> std::io::Result<()> {
    if !elevated_autostart_exists() {
        return Ok(());
    }
    if is_elevated() {
        let out = Command::new("schtasks.exe")
            .args(["/Delete", "/TN", TASK_NAME, "/F"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()?;
        if out.status.success() {
            Ok(())
        } else {
            let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
            Err(std::io::Error::other(msg))
        }
    } else {
        // Ask Windows to delete the elevated task via UAC.
        let args = HSTRING::from(format!("/Delete /TN \"{TASK_NAME}\" /F"));
        // SAFETY: strings live across the call.
        let res = unsafe { ShellExecuteW(None, w!("runas"), w!("schtasks.exe"), &args, None, SW_HIDE) };
        if (res.0 as isize) > 32 {
            Ok(())
        } else {
            Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "Administrator permission is required"))
        }
    }
}

/// True if the elevated logon task exists at all.
pub fn elevated_autostart_exists() -> bool {
    Command::new("schtasks.exe")
        .args(["/Query", "/TN", TASK_NAME])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .is_ok_and(|o| o.status.success())
}

/// True if the elevated logon task exists and points at `exe`.
pub fn has_elevated_autostart(exe: &str) -> bool {
    let Ok(out) = Command::new("schtasks.exe")
        .args(["/Query", "/TN", TASK_NAME, "/XML"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let text = decode_schtasks_output(&out.stdout);
    xml_command_matches(&text, exe)
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

fn task_xml(exe: &str) -> String {
    let cmd = xml_escape(exe);
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>false</AllowHardTerminate>
    <StartWhenAvailable>true</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{cmd}</Command>
      <Arguments>--minimized</Arguments>
    </Exec>
  </Actions>
</Task>
"#
    )
}

fn write_utf16_le_bom(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    let mut bytes = Vec::with_capacity(2 + text.len() * 2);
    bytes.extend_from_slice(&[0xFF, 0xFE]);
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    std::fs::write(path, bytes)
}

fn decode_schtasks_output(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFF, 0xFE]) && bytes.len() % 2 == 0 {
        let units: Vec<u16> = bytes[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

fn xml_command_matches(xml: &str, exe: &str) -> bool {
    let lower = xml.to_lowercase();
    let Some(start) = lower.find("<command>") else { return false };
    let rest = &xml[start + "<command>".len()..];
    let Some(end) = rest.to_lowercase().find("</command>") else { return false };
    let cmd = rest[..end].trim().trim_matches('"');
    let escaped = xml_escape(exe);
    cmd.eq_ignore_ascii_case(exe) || cmd.eq_ignore_ascii_case(&escaped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_xml_escapes_and_disables_time_limit() {
        let exe = r"C:\Users\A & B\SMC\SMC.exe";
        let xml = task_xml(exe);
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
        assert!(xml.contains("<Command>C:\\Users\\A &amp; B\\SMC\\SMC.exe</Command>"));
        assert!(xml_command_matches(&xml, exe));
        assert!(!xml_command_matches(&xml, r"C:\Other\SMC.exe"));
    }

    #[test]
    fn wait_for_zero_or_self_returns_immediately() {
        wait_for_pid(0, Duration::from_secs(5));
        wait_for_pid(std::process::id(), Duration::from_secs(5));
    }
}
