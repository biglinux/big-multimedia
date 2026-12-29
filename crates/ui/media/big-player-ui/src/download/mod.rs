//! Downloads files: `transfer` receives one, and `types` has what is known of
//! each while it runs. [`crate::download_panel`] shows them.

pub(crate) mod transfer;
mod types;

pub use transfer::filename_from_url;
pub(crate) use types::{DownloadProgress, DownloadStatus, DownloadTask};
