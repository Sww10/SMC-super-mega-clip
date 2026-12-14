//! The small server of SMC (`cloud/` in the project): themes people share, letters to the developer and their answers.
//! Its address comes from packaging/release.py. Without one, letters go the old way and themes come from a file.

use smc_json::{parse, to_string_pretty, Value};
use smc_win::http::{self, Body, HttpError};

fn base() -> Option<String> {
    // For trying things out on this PC.
    if let Some(a) = std::env::var("SMC_CLOUD").ok().filter(|_| cfg!(debug_assertions)) {
        return Some(a);
    }
    option_env!("SMC_CLOUD").filter(|a| a.starts_with("https://")).map(|a| a.trim_end_matches('/').to_string())
}

pub(crate) fn there() -> bool {
    base().is_some()
}

/// Ask it something, or (`body`) tell it something. What comes back when it says no is meant for people.
pub(crate) fn call(path: &str, body: Option<Value>) -> Result<Value, String> {
    let url = base().ok_or("This SMC has no server")? + path;
    let text = body.map(|b| to_string_pretty(&b)).unwrap_or_default();
    let (method, kind) = if text.is_empty() { ("GET", &[][..]) } else { ("POST", &[("Content-Type", "application/json")][..]) };
    let a = http::send(method, &url, kind, Body { before: text.as_bytes(), ..Body::default() }, |_, _| true).map_err(|e| match e {
        HttpError::Connection(_) => "There is no connection",
        _ => "It could not be sent",
    })?;
    let v = parse(&a.text).unwrap_or(Value::Null);
    match v.get("error").and_then(Value::as_str) {
        _ if (200..300).contains(&a.status) && v != Value::Null => Ok(v),
        Some(why) => Err(why.into()),
        None => Err(format!("The server does not answer right now ({})", a.status)),
    }
}

/// Bytes as letters, for a picture inside a text.
pub(crate) fn letters(data: &[u8]) -> String {
    const ALL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len() / 3 * 4 + 4);
    for c in data.chunks(3) {
        let n = c.iter().enumerate().fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - i * 8));
        for i in 0..4 {
            out.push(if i <= c.len() { ALL[(n >> (18 - i * 6)) as usize & 63] as char } else { '=' });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::letters;

    #[test]
    fn bytes_as_letters() {
        let l = |t: &str| letters(t.as_bytes());
        assert_eq!([l(""), l("f"), l("fo"), l("foo"), l("foobar")], ["", "Zg==", "Zm8=", "Zm9v", "Zm9vYmFy"]);
    }
}
