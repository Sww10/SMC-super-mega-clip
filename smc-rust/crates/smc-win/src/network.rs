//! How a phone in the same Wi-Fi reaches this PC, and the permission of the firewall for it.

use std::net::Ipv4Addr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_BUFFER_OVERFLOW};
use windows::Win32::NetworkManagement::IpHelper::{
    GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST,
    IF_TYPE_ETHERNET_CSMACD, IF_TYPE_IEEE80211, IP_ADAPTER_ADDRESSES_LH,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};
use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

const RULE: &str = "SMC clips to the phone";
/// Networks inside this PC or through a tunnel: no phone is in there.
const NOT_REAL: [&str; 10] =
    ["virtual", "vmware", "hyper-v", "vpn", "tap-", "wireguard", "wintun", "tunnel", "tailscale", "bluetooth"];

/// The addresses of this PC in real networks, the most likely one first.
pub fn addresses() -> Vec<Ipv4Addr> {
    let mut size = 16 * 1024u32;
    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut found: Vec<(u32, Ipv4Addr)> = vec![];
    for _ in 0..3 {
        let mut room = vec![0u64; size as usize / 8 + 1]; // u64: the list wants to lie on such a border
        let first = room.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        // SAFETY: the room is as big as said; everything in the list points into it and is read while it lives.
        unsafe {
            let r = GetAdaptersAddresses(AF_INET.0.into(), flags, None, Some(first), &mut size);
            if r == ERROR_BUFFER_OVERFLOW.0 {
                continue;
            }
            let mut at = if r == 0 { first.cast_const() } else { std::ptr::null() };
            while let Some(a) = at.as_ref() {
                at = a.Next;
                let name = a.Description.to_string().unwrap_or_default().to_lowercase();
                let real = matches!(a.IfType, IF_TYPE_ETHERNET_CSMACD | IF_TYPE_IEEE80211);
                if !real || a.OperStatus != IfOperStatusUp || NOT_REAL.iter().any(|n| name.contains(n)) {
                    continue;
                }
                // With a way out it is the network of the house, not a cable between two machines.
                let worse = if a.FirstGatewayAddress.is_null() { 100_000 } else { 0 };
                let mut ip = a.FirstUnicastAddress.cast_const();
                while let Some(u) = ip.as_ref() {
                    ip = u.Next;
                    if let Some(s) = u.Address.lpSockaddr.cast::<SOCKADDR_IN>().as_ref().filter(|s| s.sin_family == AF_INET) {
                        let v4 = Ipv4Addr::from(s.sin_addr.S_un.S_addr.to_ne_bytes());
                        if !v4.is_link_local() && !v4.is_loopback() {
                            found.push((worse + a.Ipv4Metric, v4));
                        }
                    }
                }
            }
        }
        break;
    }
    found.sort();
    found.into_iter().map(|f| f.1).collect()
}

/// Let devices of the same network reach `program` on these ports. Windows asks the user once for administrator
/// rights. An older rule that refused the program goes away, as it would win. Waits until it is done.
pub fn let_in(program: &Path, ports: &str) -> bool {
    let Ok(root) = std::env::var("SystemRoot") else { return false };
    let (netsh, program) = (format!(r"{root}\System32\netsh.exe"), program.display());
    let firewall = format!("\"{netsh}\" advfirewall firewall");
    let line = format!(
        "/d /s /c \"{firewall} delete rule name=all program=\"{program}\" & {firewall} add rule name=\"{RULE}\" dir=in action=allow \
         program=\"{program}\" protocol=TCP localport={ports} remoteip=localsubnet profile=any\""
    );
    let cmd: Vec<u16> = Path::new(&root).join(r"System32\cmd.exe").as_os_str().encode_wide().chain([0]).collect();
    let line = crate::wide(&line);
    let mut what = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(cmd.as_ptr()),
        lpParameters: PCWSTR(line.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: all strings outlive the call; the process handle is ours and closed once.
    unsafe {
        if ShellExecuteExW(&mut what).is_err() || what.hProcess.is_invalid() {
            return false; // the user said no
        }
        WaitForSingleObject(what.hProcess, 30_000);
        let mut code = 1;
        let _ = GetExitCodeProcess(what.hProcess, &mut code);
        let _ = CloseHandle(what.hProcess);
        code == 0
    }
}


#[cfg(test)]
mod tests {
    #[test]
    fn addresses_are_usable() {
        for a in super::addresses() {
            assert!(!a.is_loopback() && !a.is_unspecified(), "{a}");
        }
    }
}
