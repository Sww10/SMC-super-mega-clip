//! ffmpeg / ffprobe adapter. Everything that decides *where* to cut lives in `smc-core`; this
//! crate only runs the tools and parses what they say.

pub mod cut;
pub mod edit;
pub mod folders;
pub mod library;
pub mod timeline;
pub mod probe;
pub mod programs;
mod phone;
pub mod ready;
pub mod shots;
pub mod tools;

pub use probe::MediaInfo;
pub use tools::{MediaError, Tools};
