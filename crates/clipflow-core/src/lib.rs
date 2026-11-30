//! ClipFlow processing core.
//!
//! Everything in this crate is UI-agnostic and can run headless (tests,
//! benchmarks, the Tauri shell). Design rules, in priority order:
//!
//! 1. CPU-only is the baseline; GPU acceleration is optional and always has
//!    a CPU fallback.
//! 2. Media is processed incrementally — no module loads a whole audio or
//!    video file into RAM.
//! 3. Resource usage is bounded and driven by [`profiles::ProcessingParams`],
//!    which the performance profiles actually change.
//! 4. Edits are proposals: nothing here modifies source media.

pub mod benchmark;
pub mod cache;
pub mod captions;
pub mod chunking;
pub mod diarization;
pub mod error;
pub mod export;
pub mod editor_import;
pub mod hardware;
pub mod live;
pub mod media;
pub mod models;
pub mod multicam;
pub mod premiere;
pub mod priority;
pub mod profiles;
pub mod resources;
pub mod settings;
pub mod silence;
pub mod sync;
pub mod tasks;
pub mod timecode;
pub mod timeline_audio;
pub mod tools;
pub mod transcription;
pub mod util;

pub use error::{CoreError, Result};
