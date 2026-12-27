//! What a person changed in a video outside the list, before it came or since.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use big_audio_effects::equalizer::EQ_BAND_COUNT;
use big_media_convert::{Brightness, Clip, Crop, Cut, Look, Turn, VideoSource};
use big_media_data::i18n::ni18n;
use gtk::gio;
use serde::{Deserialize, Serialize};

use crate::joined::Joined;

/// Changes a video of the list in a window of its own, one at a time.
pub type Editor = fn(&gtk::Application, EditRequest);

/// A video of the list to change.
pub struct EditRequest {
    /// As it is already.
    pub video: Edited,
    /// The second to show first.
    pub position: f64,
    /// Takes all of it again after each change.
    pub changed: Box<dyn Fn(Edited)>,
    /// Told once the editor is gone.
    pub closed: Box<dyn Fn()>,
    /// Cancelled when the list takes no more changes to it.
    pub over: gio::Cancellable,
}

impl fmt::Debug for EditRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EditRequest")
            .field("video", &self.video)
            .finish_non_exhaustive()
    }
}

/// A video of the list with all that is changed in it.
#[derive(Debug, Clone)]
pub struct Edited {
    /// The file it begins with.
    pub path: PathBuf,
    /// What is changed in that file.
    pub edits: Edits,
    /// What more it shows.
    pub joined: Option<Joined>,
    /// What its files hold, in order. The list has none before it read them, and
    /// keeps what it knows when it is given none.
    pub sources: Vec<Arc<VideoSource>>,
}

/// The name of the file at `path`, with which a video begins, and how many
/// `more` there are.
#[must_use]
pub fn title(path: &Path, more: usize) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    let name = name.to_string_lossy();
    if more == 0 {
        return name.into_owned();
    }
    let told = ni18n(
        "{name} and {count} more",
        "{name} and {count} more",
        more as u64,
    );
    told.replace("{count}", &more.to_string())
        .replace("{name}", &name)
}

/// The changes to one video, as `VideoEntry` in `big-media-convert` takes them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Edits {
    /// Taken from the picture as it is shown, before any other change.
    pub crop: Option<Crop>,
    /// How far the picture turns.
    pub turn: Turn,
    /// Left and right change places, after the turn.
    pub is_mirrored: bool,
    /// The brightness scale the picture was made in.
    pub brightness: Brightness,
    /// Its effects, light and colors.
    pub look: Look,
    /// Seconds after its own time at which the sound is wanted, -10 to 10.
    pub sound_delay: f64,
    /// Level in dB wanted at each band, in the place of the converter's own
    /// equalizer.
    pub equalizer: Option<[f64; EQ_BAND_COUNT]>,
    /// The parts to keep, joined. Empty keeps all of it.
    pub cuts: Vec<Cut>,
}

impl Edits {
    /// Nothing changed.
    pub const NONE: Self = Self {
        crop: None,
        turn: Turn::None,
        is_mirrored: false,
        brightness: Brightness::AsWritten,
        look: Look::NONE,
        sound_delay: 0.0,
        equalizer: None,
        cuts: Vec::new(),
    };

    /// Turn the picture a quarter more on screen, to the right or to the left.
    pub fn turn_by_quarter(&mut self, is_right: bool) {
        (self.turn, _) = quarter((self.turn, self.is_mirrored), is_right);
    }

    /// Whether anything but the parts to keep changed.
    pub(crate) fn has_changes(&self) -> bool {
        *self
            != Self {
                cuts: self.cuts.clone(),
                ..Self::NONE
            }
    }

    /// Change `clip`, all but the equalizer.
    pub(crate) fn apply(&self, clip: &mut Clip) {
        clip.crop = self.crop;
        clip.turn = self.turn;
        clip.is_mirrored = self.is_mirrored;
        clip.brightness = self.brightness;
        clip.look = self.look.clone();
        clip.sound_delay = self.sound_delay;
        clip.cuts.clone_from(&self.cuts);
    }
}

/// `turn` and a quarter more on screen, to the right or to the left. The mirror
/// comes after the turn, so it swaps the two.
pub(crate) fn quarter((turn, is_mirrored): (Turn, bool), is_right: bool) -> (Turn, bool) {
    let turn = match (turn, is_right != is_mirrored) {
        (Turn::None, true) | (Turn::Half, false) => Turn::Right,
        (Turn::Right, true) | (Turn::Left, false) => Turn::Half,
        (Turn::Half, true) | (Turn::None, false) => Turn::Left,
        (Turn::Left, true) | (Turn::Right, false) => Turn::None,
    };
    (turn, is_mirrored)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Four quarters are a whole turn, and one back undoes one.
    #[test]
    fn a_turn_goes_the_way_that_shows() {
        for start in [(Turn::None, false), (Turn::Right, true)] {
            let whole = (0..4).fold(start, |turn, _| quarter(turn, true));
            assert_eq!(whole, start);
            assert_eq!(quarter(quarter(start, true), false), start);
        }
        assert_eq!(quarter((Turn::None, false), true), (Turn::Right, false));
        assert_eq!(quarter((Turn::None, true), true), (Turn::Left, true));
    }
}
