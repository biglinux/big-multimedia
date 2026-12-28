//! Generic HTTP download manager backend: streamed transfer worker with
//! cancel/progress, filename derivation, and per-task UI state. Shared by the
//! reusable [`crate::download_panel`] and any media app.

pub(crate) mod transfer;
mod types;

pub use transfer::filename_from_url;
pub(crate) use types::{DownloadProgress, DownloadStatus, DownloadTask};
