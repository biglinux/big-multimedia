//! What a file may open besides itself, settled at mpv's two stops on the way
//! to playing it.
//!
//! References are off wherever mpv opens a file by itself: the next song ahead
//! of its stop, and the subtitle beside a film. Either may be a list in
//! disguise, which would lead to its address.

use super::MpvClient;
use crate::media::references::References;

/// [`MpvClient::add_hook`] stage of `on_load`: mpv is about to open a file.
pub(super) const ON_LOAD: u64 = 0;
/// Stage of `on_preloaded`: the file is open and nothing plays yet.
pub(super) const ON_PRELOADED: u64 = 1;
/// Reply id of the search for subtitles and sounds beside an opened file.
pub(super) const NEIGHBORS: u64 = u64::MAX - 1;

pub(in crate::player::mpv_backend) const REFERENCES: &str = "file-local-options/access-references";
const OPEN_AHEAD: &str = "file-local-options/prefetch-playlist";
const LOOK_BESIDE: &str = "file-local-options/autoload-files";

#[derive(Default)]
pub(super) struct Opening {
    /// References are on until the file is open.
    follows: bool,
    /// What lies beside the file is still to be read.
    beside_later: bool,
    /// The hook mpv waits at while it reads that.
    waits: Option<u64>,
}

impl Opening {
    /// Set what the file mpv opens next may follow.
    pub(super) fn starts(&mut self, mpv: &MpvClient, references: References) {
        *self = Self::default();
        match references {
            References::Refused => {}
            References::Address => {
                // The sounds and pictures of a page open as they are chosen.
                mpv.set_property_logged(REFERENCES, true);
                mpv.set_property_logged(OPEN_AHEAD, false);
            }
            References::LocalFile => {
                mpv.set_property_logged(REFERENCES, true);
                self.follows = true;
                self.beside_later = mpv.get_property::<bool>("autoload-files").unwrap_or(false);
                if self.beside_later {
                    mpv.set_property_logged(LOOK_BESIDE, false);
                }
            }
        }
    }

    /// The file is open. Returns whether mpv may go on past `hook` now, or
    /// only after [`Self::neighbors_read`].
    pub(super) fn opened(&mut self, mpv: &MpvClient, hook: u64) -> bool {
        if std::mem::take(&mut self.follows) {
            mpv.set_property_logged(REFERENCES, false);
        }
        if !std::mem::take(&mut self.beside_later) {
            return true;
        }
        mpv.set_property_logged(LOOK_BESIDE, true);
        let asked = mpv.command_async(NEIGHBORS, "rescan-external-files", &["keep-selection"]);
        match asked {
            Ok(()) => self.waits = Some(hook),
            Err(error) => log::error!("Cannot look for subtitles beside a file: {error}"),
        }
        self.waits.is_none()
    }

    /// The hook mpv may go on past, once it read what lies beside the file.
    pub(super) fn neighbors_read(&mut self) -> Option<u64> {
        self.waits.take()
    }
}
