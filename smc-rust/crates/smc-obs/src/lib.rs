//! Talking to OBS. Layers, bottom up:
//! `hash` (SHA-1/SHA-256/base64) -> `ws` (WebSocket) -> `protocol` (obs-websocket v5 messages)
//! -> `client` (requests/events) -> `replay` (what SMC does with a replay buffer).
//! Beside them: `engine` (the OBS process, Windows only) and `supervisor` (keeps it alive).

pub mod client;
#[cfg(windows)]
pub mod engine;
pub mod hash;
pub mod protocol;
pub mod replay;
pub mod setup;
pub mod supervisor;
pub mod ws;

pub use client::{Event, ObsClient, ObsError};

#[cfg(test)]
mod fake;
