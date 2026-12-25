//! Give clips to others: upload them for a link, post them in a Discord channel, or copy them into
//! the folder of a cloud program. No service here needs a password or a key of ours.

pub mod folders;
pub mod links;

use std::hash::{BuildHasher, RandomState};
use std::path::Path;

use smc_json::{parse, Value};
use smc_win::http::{self, Answer, Body, HttpError};

pub use links::Sent;

/// What Discord accepts in a channel without boosts.
pub const DISCORD_BYTES: u64 = 10 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    GoFile,
    Catbox,
    Filebin,
    Discord,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ShareError {
    NoConnection(&'static str),
    /// The service said no; its status and the beginning of its answer.
    Refused(&'static str, u32, String),
    TooBig(&'static str, u64),
    NoWebhook,
    File(String),
    Stopped,
}

impl std::fmt::Display for ShareError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ShareError::NoConnection(who) => write!(f, "No connection to {who}"),
            ShareError::Refused(who, 404, _) => write!(f, "{who} does not know this any more"),
            ShareError::Refused(who, 413, _) => write!(f, "The clip is too big for {who}"),
            ShareError::Refused(who, 429, _) => write!(f, "{who} wants a break; try again in a few minutes"),
            ShareError::Refused(who, code, _) => write!(f, "{who} refused it ({code}). Try another service"),
            ShareError::TooBig(who, mb) => write!(f, "{who} takes clips up to {mb} MB. GoFile takes bigger ones"),
            ShareError::NoWebhook => write!(f, "Paste the webhook of your Discord channel first"),
            ShareError::File(e) => write!(f, "The clip can not be read: {e}"),
            ShareError::Stopped => write!(f, "Stopped"),
        }
    }
}

impl Service {
    pub const ALL: [Service; 4] = [Service::GoFile, Service::Catbox, Service::Filebin, Service::Discord];

    /// For the settings file.
    pub fn id(self) -> &'static str {
        ["gofile", "catbox", "filebin", "discord"][self as usize]
    }

    pub fn from_id(id: &str) -> Option<Service> {
        Service::ALL.into_iter().find(|s| s.id() == id)
    }

    pub fn name(self) -> &'static str {
        ["GoFile", "Catbox", "Filebin", "Discord channel"][self as usize]
    }

    pub fn about(self) -> &'static str {
        [
            "Any size. A page where people can watch or download. GoFile removes it after a while.",
            "Up to 200 MB. The video opens by itself, also inside Discord. Stays online, and can not be deleted later.",
            "Opens as a download page. Gone by itself after about a week.",
            "Posts the clip in your own channel. Longer clips are shrunk to fit Discord's limit.",
        ][self as usize]
    }

    pub fn most_megabytes(self) -> Option<u64> {
        (self == Service::Catbox).then_some(200)
    }
}

/// Is this the address of a Discord webhook? The clip is never sent anywhere else.
pub fn is_webhook(url: &str) -> bool {
    let hosts = ["discord.com", "discordapp.com", "ptb.discord.com", "canary.discord.com"];
    let Some((host, path)) = url.strip_prefix("https://").and_then(|r| r.split_once('/')) else { return false };
    let Some((id, token)) = path.strip_prefix("api/webhooks/").and_then(|p| p.split_once('/')) else { return false };
    hosts.contains(&host)
        && !id.is_empty()
        && id.bytes().all(|b| b.is_ascii_digit())
        && token.len() >= 20
        && token.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Upload a file under `name`. Blocks. `progress`: 0 to 1; false stops it.
pub fn upload(
    service: Service, webhook: &str, file: &Path, name: &str, mut progress: impl FnMut(f32) -> bool,
) -> Result<Sent, ShareError> {
    let who = service.name();
    let bytes = std::fs::metadata(file).map_err(|e| ShareError::File(e.to_string()))?.len();
    if let Some(mb) = service.most_megabytes().filter(|mb| bytes > mb * 1024 * 1024) {
        return Err(ShareError::TooBig(who, mb));
    }
    if service == Service::Discord && !is_webhook(webhook) {
        return Err(ShareError::NoWebhook);
    }
    let (secret, bin) = (random(), random());
    let boundary = format!("----smc{secret}");
    let (fields, field): (&[(&str, &str)], &str) = match service {
        Service::GoFile => (&[], "file"),
        Service::Catbox => (&[("reqtype", "fileupload")], "fileToUpload"),
        Service::Discord => (&[], "files[0]"),
        Service::Filebin => (&[], ""),
    };
    let (before, after) = form(&boundary, fields, field, name);
    let multipart = format!("multipart/form-data; boundary={boundary}");
    let (url, kind, body) = match service {
        Service::GoFile => ("https://upload.gofile.io/uploadfile".into(), multipart.as_str(), true),
        Service::Catbox => ("https://catbox.moe/user/api.php".into(), multipart.as_str(), true),
        Service::Discord => (format!("{webhook}?wait=true"), multipart.as_str(), true),
        Service::Filebin => (format!("https://filebin.net/smc{bin}/{}", percent(name)), "application/octet-stream", false),
    };
    let (before, after) = if body { (&*before, &*after) } else { (&b""[..], &b""[..]) };
    let headers = [("Content-Type", kind), ("Accept", "application/json")];
    let answer = http::send("POST", &url, &headers, Body { before, file: Some(file), after }, |sent, total| {
        progress(sent as f32 / total.max(1) as f32)
    });
    let answer = good(who, answer)?;
    understand(service, webhook, &bin, &answer.text)
        .map(|(link, remove)| Sent { service, name: name.into(), link, remove, when: links::now() })
        .ok_or_else(|| ShareError::Refused(who, answer.status, beginning(&answer.text)))
}

/// Post a ready message (JSON) in a Discord channel.
pub fn post(webhook: &str, message: &str) -> Result<(), ShareError> {
    // What stands behind "?" only says how the message is shown.
    if !is_webhook(webhook.split('?').next().unwrap_or_default()) {
        return Err(ShareError::NoWebhook);
    }
    let body = Body { before: message.as_bytes(), ..Body::default() };
    good("The server", http::send("POST", webhook, &[("Content-Type", "application/json")], body, |_, _| true)).map(drop)
}

/// Take something back. Afterwards the link is dead.
pub fn remove(sent: &Sent) -> Result<(), ShareError> {
    let who = sent.service.name();
    let none = |_, _| true;
    let (what, key) = sent.remove.split_once(' ').unwrap_or((&sent.remove, ""));
    let answer = match sent.service {
        Service::GoFile => {
            let auth = format!("Bearer {key}");
            let body = format!("{{\"contentsId\":\"{what}\"}}");
            let headers = [("Authorization", auth.as_str()), ("Content-Type", "application/json")];
            http::send("DELETE", "https://api.gofile.io/contents", &headers, Body { before: body.as_bytes(), ..Body::default() }, none)
        }
        Service::Filebin => http::send("DELETE", &format!("https://filebin.net/{what}"), &[], Body::default(), none),
        Service::Discord if is_webhook(key) => {
            http::send("DELETE", &format!("{key}/messages/{what}"), &[], Body::default(), none)
        }
        _ => return Err(ShareError::Refused(who, 0, String::new())),
    };
    match good(who, answer) {
        Ok(_) | Err(ShareError::Refused(_, 404, _)) => Ok(()), // gone already
        Err(e) => Err(e),
    }
}

fn good(who: &'static str, answer: Result<Answer, HttpError>) -> Result<Answer, ShareError> {
    match answer {
        Ok(a) if (200..300).contains(&a.status) => Ok(a),
        Ok(a) => Err(ShareError::Refused(who, a.status, beginning(&a.text))),
        Err(HttpError::File(e)) => Err(ShareError::File(e.to_string())),
        Err(HttpError::Stopped) => Err(ShareError::Stopped),
        Err(_) => Err(ShareError::NoConnection(who)),
    }
}

fn beginning(text: &str) -> String {
    text.chars().take(200).collect()
}

/// The link, and what `remove` needs later ("what key"; empty if it can not be removed).
fn understand(service: Service, webhook: &str, bin: &str, text: &str) -> Option<(String, String)> {
    let json = parse(text).ok();
    let get = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    match service {
        Service::GoFile => {
            let data = json.as_ref()?.get("data")?;
            let link = get(data, "downloadPage").filter(|l| l.starts_with("https://gofile.io/"))?;
            let remove = match (get(data, "id"), get(data, "guestToken")) {
                (Some(id), Some(token)) => format!("{id} {token}"),
                _ => String::new(),
            };
            Some((link, remove))
        }
        Service::Catbox => {
            let link = text.trim();
            link.starts_with("https://files.catbox.moe/").then(|| (link.to_string(), String::new()))
        }
        Service::Filebin => Some((format!("https://filebin.net/smc{bin}"), format!("smc{bin}"))),
        // Discord's links to the file end after a day, so there is none to give away.
        Service::Discord => Some((String::new(), format!("{} {webhook}", get(json.as_ref()?, "id")?))),
    }
}

/// MIME type inferred from filename extension for multipart uploads.
fn mime_for(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or_default().to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        _ => "video/mp4",
    }
}

/// The text before and after the file in a web form.
fn form(boundary: &str, fields: &[(&str, &str)], field: &str, name: &str) -> (Vec<u8>, Vec<u8>) {
    let mut t = String::new();
    for (k, v) in fields {
        t += &format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n");
    }
    let name: String = name.chars().filter(|c| !c.is_control() && *c != '"' && *c != '\\').collect();
    let mime = mime_for(&name);
    t += &format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{name}\"\r\nContent-Type: {mime}\r\n\r\n"
    );
    (t.into_bytes(), format!("\r\n--{boundary}--\r\n").into_bytes())
}

/// For use in an address.
pub fn percent(text: &str) -> String {
    let keep = |b: u8| b.is_ascii_alphanumeric() || b"-_.".contains(&b);
    text.bytes().map(|b| if keep(b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Nobody can guess it: the standard library takes its hash keys from the system's random numbers.
fn random() -> String {
    (0..2).map(|i| format!("{:016x}", RandomState::new().hash_one(i))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOOK: &str = "https://discord.com/api/webhooks/123456/abcdefghijklmnopqrstuvwxyz-_0";

    #[test]
    fn clips_only_go_to_real_webhooks() {
        assert!(is_webhook(HOOK));
        for bad in [
            "",
            "http://discord.com/api/webhooks/1/abcdefghijklmnopqrstuvwxyz",
            "https://evil.com/api/webhooks/1/abcdefghijklmnopqrstuvwxyz",
            "https://discord.com.evil.com/api/webhooks/1/abcdefghijklmnopqrstuvwxyz",
            "https://discord.com/api/webhooks/1/abcdefghijklmnopqrstuvwxyz?x=1",
            "https://discord.com/api/webhooks/x/abcdefghijklmnopqrstuvwxyz",
        ] {
            assert!(!is_webhook(bad), "{bad}");
        }
    }

    #[test]
    fn understands_the_answers() {
        let gofile = r#"{"data":{"downloadPage":"https://gofile.io/d/aOL","guestToken":"tok","id":"8ae"},"status":"ok"}"#;
        assert_eq!(understand(Service::GoFile, "", "", gofile), Some(("https://gofile.io/d/aOL".into(), "8ae tok".into())));
        assert_eq!(understand(Service::GoFile, "", "", r#"{"status":"error"}"#), None);
        assert_eq!(understand(Service::Catbox, "", "", "https://files.catbox.moe/a.mp4\n").unwrap().0, "https://files.catbox.moe/a.mp4");
        assert_eq!(understand(Service::Catbox, "", "", "No files given."), None);
        assert_eq!(understand(Service::Discord, HOOK, "", r#"{"id":"77"}"#), Some((String::new(), format!("77 {HOOK}"))));
    }

    #[test]
    fn names_can_not_break_out_of_the_form() {
        let (before, after) = form("B", &[("reqtype", "fileupload")], "file", "لعبة\"\r\nX: 1.mp4");
        let before = String::from_utf8(before).unwrap();
        assert!(before.contains("filename=\"لعبةX: 1.mp4\"\r\nContent-Type: video/mp4"), "{before}");
        let (png_before, _) = form("B", &[], "files[0]", "theme.png");
        assert!(String::from_utf8(png_before).unwrap().contains("Content-Type: image/png"));
        assert!(before.starts_with("--B\r\nContent-Disposition: form-data; name=\"reqtype\"\r\n\r\nfileupload\r\n--B\r\n"));
        assert_eq!(after, b"\r\n--B--\r\n");
        assert_eq!(percent("a ب/.mp4"), "a%20%D8%A8%2F.mp4");
        assert_ne!(random(), random());
    }

    /// cargo test -p smc-share -- --ignored   (needs a connection; everything sent is deleted again)
    #[test]
    #[ignore]
    fn real_services_take_a_file_and_delete_it() {
        let file = std::env::temp_dir().join(format!("smc-share-{}.mp4", std::process::id()));
        std::fs::write(&file, vec![7u8; 700_000]).unwrap();
        for s in [Service::GoFile, Service::Filebin] {
            let mut last = 0.0;
            let sent = upload(s, "", &file, "SMC test صورة.mp4", |p| {
                assert!(p >= last);
                last = p;
                true
            })
            .unwrap();
            println!("{sent:?}");
            assert_eq!(last, 1.0);
            remove(&sent).unwrap();
            assert_eq!(upload(s, "", &file, "x.mp4", |p| p < 0.5), Err(ShareError::Stopped));
        }
        std::fs::remove_file(&file).unwrap();
    }
}
