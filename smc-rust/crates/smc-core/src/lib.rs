//! SMC core: pure domain logic with **no dependencies and no I/O**.
//!
//! Everything that decides *what should happen* lives here; the crates around it (OBS link,
//! audio, media, UI, Windows glue) only decide *how*. That keeps the rules testable on any OS
//! and makes every behaviour in the Python version a unit test instead of a hope.

pub mod config;
pub mod cuts;
pub mod games;
pub mod hotkey;
pub mod replay;
pub mod sound;
pub mod stats;
pub mod theme;
pub mod version;
