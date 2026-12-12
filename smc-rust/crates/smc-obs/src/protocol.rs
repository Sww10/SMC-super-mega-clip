//! obs-websocket v5 messages (the JSON subprotocol).

use smc_json::{parse, to_string_pretty, Value};

use crate::hash::{base64_encode, sha256};

pub const OP_HELLO: i64 = 0;
pub const OP_IDENTIFY: i64 = 1;
pub const OP_IDENTIFIED: i64 = 2;
pub const OP_EVENT: i64 = 5;
pub const OP_REQUEST: i64 = 6;
pub const OP_RESPONSE: i64 = 7;

/// Request status: OBS is still loading (it accepts connections a second or two before).
pub const STATUS_NOT_READY: i64 = 207;
/// Request status: the output (recording, replay buffer) already runs.
pub const STATUS_OUTPUT_RUNNING: i64 = 500;
/// Close code for a wrong password.
pub const CLOSE_AUTH_FAILED: u16 = 4009;

/// Event categories we ask for: General (1) + Outputs (64: record / replay buffer).
pub const EVENT_SUBSCRIPTIONS: i64 = 1 | 64;

/// `base64(sha256( base64(sha256(password + salt)) + challenge ))`
pub fn auth_string(password: &str, salt: &str, challenge: &str) -> String {
    let secret = base64_encode(&sha256(format!("{password}{salt}").as_bytes()));
    base64_encode(&sha256(format!("{secret}{challenge}").as_bytes()))
}

fn compact(v: &Value) -> String {
    // the pretty printer is the only writer we have; whitespace is legal JSON
    to_string_pretty(v)
}

pub fn identify(auth: Option<String>) -> String {
    let mut d = vec![
        ("rpcVersion".to_string(), Value::Int(1)),
        ("eventSubscriptions".to_string(), Value::Int(EVENT_SUBSCRIPTIONS)),
    ];
    if let Some(a) = auth {
        d.push(("authentication".into(), Value::Str(a)));
    }
    compact(&Value::Obj(vec![("op".into(), Value::Int(OP_IDENTIFY)), ("d".into(), Value::Obj(d))]))
}

pub fn request(kind: &str, id: &str, data: Option<Value>) -> String {
    let mut d = vec![
        ("requestType".to_string(), Value::from(kind)),
        ("requestId".to_string(), Value::from(id)),
    ];
    if let Some(x) = data {
        d.push(("requestData".into(), x));
    }
    compact(&Value::Obj(vec![("op".into(), Value::Int(OP_REQUEST)), ("d".into(), Value::Obj(d))]))
}

#[derive(Debug, PartialEq)]
pub enum Incoming {
    Hello { auth: Option<(String, String)> }, // (challenge, salt)
    Identified,
    Event { kind: String, data: Value },
    Response { id: String, ok: bool, code: i64, comment: String, data: Value },
    Other(i64),
}

pub fn decode(text: &str) -> Option<Incoming> {
    let v = parse(text).ok()?;
    let op = v.get("op")?.as_i64()?;
    let d = v.get("d").cloned().unwrap_or(Value::Null);
    Some(match op {
        OP_HELLO => Incoming::Hello {
            auth: d.get("authentication").and_then(|a| {
                Some((a.get("challenge")?.as_str()?.to_string(), a.get("salt")?.as_str()?.to_string()))
            }),
        },
        OP_IDENTIFIED => Incoming::Identified,
        OP_EVENT => Incoming::Event {
            kind: d.get("eventType")?.as_str()?.to_string(),
            data: d.get("eventData").cloned().unwrap_or(Value::Null),
        },
        OP_RESPONSE => {
            let st = d.get("requestStatus")?;
            Incoming::Response {
                id: d.get("requestId")?.as_str()?.to_string(),
                ok: st.get("result")?.as_bool()?,
                code: st.get("code").and_then(Value::as_i64).unwrap_or(0),
                comment: st.get("comment").and_then(Value::as_str).unwrap_or("").to_string(),
                data: d.get("responseData").cloned().unwrap_or(Value::Null),
            }
        }
        other => Incoming::Other(other),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_matches_the_obs_websocket_docs_example() {
        // example from the obs-websocket v5 protocol documentation
        assert_eq!(
            auth_string(
                "supersecretpassword",
                "lM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI=",
                "+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY="
            ),
            "1Ct943GAT+6YQUUX47Ia/ncufilbe6+oD6lY+5kaCu4="
        );
    }

    #[test]
    fn decodes_the_message_kinds() {
        let hello = r#"{"op":0,"d":{"obsWebSocketVersion":"5.5.0","rpcVersion":1,"authentication":{"challenge":"c","salt":"s"}}}"#;
        assert_eq!(decode(hello), Some(Incoming::Hello { auth: Some(("c".into(), "s".into())) }));
        assert_eq!(decode(r#"{"op":0,"d":{"rpcVersion":1}}"#), Some(Incoming::Hello { auth: None }));
        assert_eq!(decode(r#"{"op":2,"d":{"negotiatedRpcVersion":1}}"#), Some(Incoming::Identified));
        let resp = r#"{"op":7,"d":{"requestType":"X","requestId":"7","requestStatus":{"result":false,"code":600,"comment":"nope"}}}"#;
        assert_eq!(
            decode(resp),
            Some(Incoming::Response { id: "7".into(), ok: false, code: 600, comment: "nope".into(), data: Value::Null })
        );
        assert!(matches!(decode(r#"{"op":5,"d":{"eventType":"ReplayBufferSaved","eventData":{"savedReplayPath":"a"}}}"#), Some(Incoming::Event { .. })));
        assert_eq!(decode("garbage"), None);
    }

    #[test]
    fn built_messages_are_valid_json() {
        let m = parse(&request("GetVersion", "1", None)).unwrap();
        assert_eq!(m.get("op").unwrap().as_i64(), Some(OP_REQUEST));
        let i = parse(&identify(Some("a".into()))).unwrap();
        assert_eq!(i.get("d").unwrap().get("authentication").unwrap().as_str(), Some("a"));
        assert!(parse(&identify(None)).unwrap().get("d").unwrap().get("authentication").is_none());
    }
}
