//! What a person changed in a video before it came to the list.

use big_audio_effects::equalizer::EQ_BAND_COUNT;
use big_media_convert::{Brightness, Crop, Cut, Look, Turn, VideoEntry};
use serde::{Deserialize, Serialize};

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

    /// Whether anything but the parts to keep changed.
    pub(crate) fn has_changes(&self) -> bool {
        *self
            != Self {
                cuts: self.cuts.clone(),
                ..Self::NONE
            }
    }

    pub(crate) fn apply(&self, video: &mut VideoEntry) {
        video.crop = self.crop;
        video.turn = self.turn;
        video.is_mirrored = self.is_mirrored;
        video.brightness = self.brightness;
        video.look = self.look.clone();
        video.sound_delay = self.sound_delay;
        video.cuts.clone_from(&self.cuts);
        if let Some(equalizer) = self.equalizer {
            video.output.effects.equalizer = equalizer;
        }
    }
}
