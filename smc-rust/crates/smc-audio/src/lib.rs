//! The 4-track audio engine's control side. The real-time work (per-process WASAPI loopback,
//! mixing) lives in the native OBS plugin; this crate only
//!  * writes `config.ini` that the plugin watches (game, mic, gains, mutes),
//!  * reads the `status.json` it publishes,
//!  * models the microphone choice (default / off / a device) for the picker,
//!  * converts an OBS scene collection to / from the native sources.
//!
//! No audio passes through here, so nothing in this crate can glitch a recording.

pub mod control;
pub mod mic;
pub mod scene;

pub use control::{ControlChannel, ControlConfig};
