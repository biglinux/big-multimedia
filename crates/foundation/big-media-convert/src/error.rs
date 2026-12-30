//! Why a conversion failed, in words for the person, with FFmpeg's own in the
//! details.

use std::fmt;
use std::io;
use std::path::Path;

use big_media_data::i18n::i18n;
use rustix::io::Errno;
use serde::{Deserialize, Serialize};

use crate::process::level;

/// Why a conversion made no file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Error {
    /// [`crate::Cancel::cancel`] stopped it.
    Cancelled,
    /// It could not be done.
    Failed {
        /// What happened and what to do, for the person.
        message: String,
        /// What FFmpeg or the system said.
        details: String,
        /// The drive of the new file has no room left for it.
        lacks_room: bool,
    },
}

pub(crate) type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub(crate) fn new(message: String) -> Self {
        Self::with_details(message, String::new())
    }

    pub(crate) fn with_details(message: String, details: String) -> Self {
        Self::Failed {
            message,
            details,
            lacks_room: false,
        }
    }

    /// The failure to read the file at `path`, which a person is told the name of.
    pub(crate) fn reading(path: &Path, error: io::Error) -> Self {
        match path.file_name() {
            Some(name) if error.kind() == io::ErrorKind::NotFound => {
                let message =
                    i18n("{file} is not there any more. If it is on a drive, connect the drive.");
                let details = format!("{}: {error}", path.display());
                Self::with_details(message.replace("{file}", &name.to_string_lossy()), details)
            }
            _ => error.into(),
        }
    }

    fn without_room(details: String) -> Self {
        Self::Failed {
            message: i18n("There is not enough free disk space. Free some space and try again."),
            details,
            lacks_room: true,
        }
    }

    /// The failure behind what FFmpeg printed before it ended.
    pub(crate) fn from_diagnostics(diagnostics: &[u8]) -> Self {
        let details = String::from_utf8_lossy(diagnostics);
        let details: Vec<&str> = details
            .lines()
            .filter(|line| !matches!(level(line.as_bytes()), Some((b"info" | b"warning", _))))
            .collect();
        let details = details.join("\n").trim().to_owned();
        let text = details.to_lowercase();
        let has = |words: &str| text.contains(words);
        if has("no space left") || has("disk quota") {
            return Self::without_room(details);
        }
        let message = if has("permission denied") {
            i18n("The file or destination is not accessible. Check its permissions.")
        } else if has("unknown encoder") || has("encoder not found") {
            i18n("The required encoder is unavailable. Install a compatible FFmpeg package.")
        } else if has("no such filter") {
            i18n("A selected effect is unavailable in this FFmpeg installation.")
        } else {
            i18n("The file could not be processed. Check it and the selected output settings.")
        };
        Self::with_details(message, details)
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        use io::ErrorKind::{NotFound, QuotaExceeded, StorageFull};

        if matches!(error.kind(), StorageFull | QuotaExceeded) {
            return Self::without_room(error.to_string());
        }
        if error.kind() == NotFound {
            let message = i18n(
                "A file or folder is not there any more. If it is on a drive, connect the drive.",
            );
            return Self::with_details(message, error.to_string());
        }
        let is_gone = [Errno::IO, Errno::NODEV, Errno::NXIO]
            .iter()
            .any(|gone| error.raw_os_error() == Some(gone.raw_os_error()));
        let message = if is_gone {
            i18n("The drive stopped answering. Connect it again and try once more.")
        } else {
            i18n(
                "The file or destination could not be accessed. Check permissions and free disk space.",
            )
        };
        Self::with_details(message, error.to_string())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => {
                formatter.write_str(&i18n("Conversion cancelled. No incomplete file was saved."))
            }
            Self::Failed { message, .. } => formatter.write_str(message),
        }
    }
}

impl std::error::Error for Error {}
