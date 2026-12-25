//! Minimal WebSocket client (RFC 6455): text frames, ping/pong, close, fragmentation.
//! OBS runs on localhost, so no TLS.

use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use crate::hash::{base64_encode, sha1};

const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const MAX_MESSAGE: usize = 16 * 1024 * 1024;

#[derive(Debug)]
pub enum WsError {
    Io(io::Error),
    Handshake(String),
    Protocol(&'static str),
    Closed,
    /// No message arrived within the timeout (the connection is still fine).
    Timeout,
}

impl std::fmt::Display for WsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WsError::Io(e) => write!(f, "{e}"),
            WsError::Handshake(s) => write!(f, "websocket handshake failed: {s}"),
            WsError::Protocol(s) => write!(f, "websocket protocol error: {s}"),
            WsError::Closed => write!(f, "connection closed"),
            WsError::Timeout => write!(f, "timed out"),
        }
    }
}
impl std::error::Error for WsError {}
impl From<io::Error> for WsError {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => WsError::Timeout,
            // OBS was killed or crashed
            io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted | io::ErrorKind::BrokenPipe => {
                WsError::Closed
            }
            _ => WsError::Io(e),
        }
    }
}

pub fn accept_key(client_key: &str) -> String {
    base64_encode(&sha1(format!("{client_key}{GUID}").as_bytes()))
}

fn nonce() -> String {
    // Not a secret: the key only has to be unpredictable enough to defeat caching proxies.
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(1);
    let mut b = [0u8; 16];
    let mut x = (t as u64) ^ ((std::process::id() as u64) << 32) | 1;
    for byte in &mut b {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *byte = (x >> 24) as u8;
    }
    base64_encode(&b)
}

pub struct WebSocket {
    stream: TcpStream,
    buf: Vec<u8>,
    partial: Vec<u8>,
    mask_seed: u64,
    /// Why the server closed the connection, once it has.
    pub close_code: Option<u16>,
}

impl WebSocket {
    pub fn connect(addr: &str, path: &str, timeout: Duration) -> Result<WebSocket, WsError> {
        let sa = addr
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| WsError::Handshake("address did not resolve".into()))?;
        let mut stream = TcpStream::connect_timeout(&sa, timeout)?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        let key = nonce();
        write!(
            stream,
            "GET {path} HTTP/1.1\r\nHost: {addr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Protocol: obswebsocket.json\r\n\r\n"
        )?;
        // read the response head
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            if stream.read(&mut byte)? == 0 {
                return Err(WsError::Handshake("connection closed during handshake".into()));
            }
            head.push(byte[0]);
            if head.len() > 8192 {
                return Err(WsError::Handshake("response too large".into()));
            }
        }
        let text = String::from_utf8_lossy(&head).to_string();
        if !text.starts_with("HTTP/1.1 101") {
            return Err(WsError::Handshake(text.lines().next().unwrap_or("").to_string()));
        }
        let want = accept_key(&key);
        let ok = text.lines().any(|l| {
            l.split_once(':').is_some_and(|(k, v)| k.trim().eq_ignore_ascii_case("sec-websocket-accept") && v.trim() == want)
        });
        if !ok {
            return Err(WsError::Handshake("bad Sec-WebSocket-Accept".into()));
        }
        Ok(WebSocket {
            stream,
            buf: Vec::new(),
            partial: Vec::new(),
            mask_seed: nonce().len() as u64 ^ 0x9E37_79B9_7F4A_7C15,
            close_code: None,
        })
    }

    pub fn set_timeout(&mut self, t: Duration) -> io::Result<()> {
        self.stream.set_read_timeout(Some(t))
    }

    fn next_mask(&mut self) -> [u8; 4] {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
        self.mask_seed = self.mask_seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407) ^ t as u64;
        ((self.mask_seed >> 32) as u32).to_be_bytes()
    }

    fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), WsError> {
        let mask = self.next_mask();
        let mut f = Vec::with_capacity(payload.len() + 14);
        f.push(0x80 | opcode);
        match payload.len() {
            n if n < 126 => f.push(0x80 | n as u8),
            n if n <= 0xFFFF => {
                f.push(0x80 | 126);
                f.extend_from_slice(&(n as u16).to_be_bytes());
            }
            n => {
                f.push(0x80 | 127);
                f.extend_from_slice(&(n as u64).to_be_bytes());
            }
        }
        f.extend_from_slice(&mask);
        f.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        self.stream.write_all(&f)?;
        Ok(())
    }

    pub fn send_text(&mut self, text: &str) -> Result<(), WsError> {
        self.send_frame(0x1, text.as_bytes())
    }

    pub fn close(&mut self) {
        let _ = self.send_frame(0x8, &1000u16.to_be_bytes());
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }

    fn fill(&mut self, n: usize) -> Result<(), WsError> {
        let mut tmp = [0u8; 4096];
        while self.buf.len() < n {
            let r = self.stream.read(&mut tmp)?;
            if r == 0 {
                return Err(WsError::Closed);
            }
            self.buf.extend_from_slice(&tmp[..r]);
        }
        Ok(())
    }

    /// Next complete text message. Answers pings, stops on close.
    pub fn recv_text(&mut self) -> Result<String, WsError> {
        loop {
            // parse a frame header without consuming until the whole frame is buffered
            self.fill(2)?;
            let b0 = self.buf[0];
            let b1 = self.buf[1];
            let fin = b0 & 0x80 != 0;
            let opcode = b0 & 0x0F;
            let masked = b1 & 0x80 != 0;
            let (len, head) = match b1 & 0x7F {
                126 => {
                    self.fill(4)?;
                    (u16::from_be_bytes([self.buf[2], self.buf[3]]) as usize, 4)
                }
                127 => {
                    self.fill(10)?;
                    let mut a = [0u8; 8];
                    a.copy_from_slice(&self.buf[2..10]);
                    (u64::from_be_bytes(a) as usize, 10)
                }
                n => (n as usize, 2),
            };
            if len > MAX_MESSAGE {
                self.partial.clear();
                return Err(WsError::Protocol("frame too large"));
            }
            let total = head + if masked { 4 } else { 0 } + len;
            self.fill(total)?;
            let mut payload = self.buf[head + if masked { 4 } else { 0 }..total].to_vec();
            if masked {
                let m = [self.buf[head], self.buf[head + 1], self.buf[head + 2], self.buf[head + 3]];
                payload.iter_mut().enumerate().for_each(|(i, b)| *b ^= m[i % 4]);
            }
            self.buf.drain(..total);
            match opcode {
                0x0 | 0x1 => {
                    if opcode == 0x1 {
                        self.partial.clear();
                    }
                    self.partial.extend_from_slice(&payload);
                    if self.partial.len() > MAX_MESSAGE {
                        self.partial.clear();
                        return Err(WsError::Protocol("message too large"));
                    }
                    if fin {
                        let message = std::mem::take(&mut self.partial);
                        return String::from_utf8(message).map_err(|_| WsError::Protocol("invalid UTF-8"));
                    }
                }
                0x9 => self.send_frame(0xA, &payload)?, // ping -> pong
                0xA => {}
                0x8 => {
                    self.partial.clear();
                    self.close_code = payload.first_chunk().map(|b| u16::from_be_bytes(*b));
                    // OBS waits for this answer before it can quit
                    let _ = self.send_frame(0x8, &payload);
                    return Err(WsError::Closed);
                }
                _ => {
                    self.partial.clear();
                    return Err(WsError::Protocol("unsupported opcode"));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc6455_accept_example() {
        assert_eq!(accept_key("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[test]
    fn fragmented_message_survives_read_timeout() {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = Vec::new();
            let mut b = [0u8; 1];
            while !req.ends_with(b"\r\n\r\n") {
                s.read_exact(&mut b).unwrap();
                req.push(b[0]);
            }
            let text = String::from_utf8_lossy(&req);
            let key = text
                .lines()
                .find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("sec-websocket-key")).map(|(_, v)| v.trim()))
                .unwrap();
            let accept = accept_key(key);
            write!(s, "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n").unwrap();
            // Fragment 1: fin = 0, opcode = 0x1 ("hello ")
            s.write_all(&[0x01, 6]).unwrap();
            s.write_all(b"hello ").unwrap();
            s.flush().unwrap();
            std::thread::sleep(Duration::from_millis(120));
            // Fragment 2: fin = 1, opcode = 0x0 ("world")
            s.write_all(&[0x80, 5]).unwrap();
            s.write_all(b"world").unwrap();
            s.flush().unwrap();
        });
        let mut ws = WebSocket::connect(&addr.to_string(), "/", Duration::from_secs(2)).unwrap();
        ws.set_timeout(Duration::from_millis(40)).unwrap();
        assert!(matches!(ws.recv_text(), Err(WsError::Timeout)));
        ws.set_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(ws.recv_text().unwrap(), "hello world");
        server.join().unwrap();
    }
}
