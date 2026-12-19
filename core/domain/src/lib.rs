//! Mix2DO's domain core: import, audio read in place, the track library, the project model
//! with its layout rule and history, the mixer and playback.
//!
//! Everything goes through [`core::Core`]: the app by way of `mix2do_bridge`, and the CLI.

pub mod core;
pub mod engine;
pub mod error;
pub mod events;
pub mod files;
pub mod flac;
pub mod import;
pub mod library;
pub mod model;
mod saver;
pub mod source;
pub mod tracklist;

pub use crate::core::{Core, CoreConfig, default_data_dir};
pub use error::{CoreError, Result};
pub use events::{Event, EventKind, EventSink};

/// All model times are frames at this rate.
pub const SAMPLE_RATE: i64 = 96_000;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// A poisoned lock still holds consistent data here (every critical section restores its
/// invariants before it can panic), so it is used as it is.
pub(crate) fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}
