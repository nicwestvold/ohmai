//! Local session observations shared by the CLI and, eventually, the Mac app.
//! Keep presentation, persistence and power decisions outside this library.

pub mod claude;
pub mod codex;
mod model;
mod process;
mod scan;

pub use model::*;

/// Identifies the engine used by a client when comparing observations.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

mod observer;
pub use observer::{Observer, Sources};
mod watch;
pub use watch::Watch;
