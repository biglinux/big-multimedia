//! What a person chose for one video, in the place of the choices for all.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fmt;
use std::rc::Rc;

use big_media_convert::{Crop, Encoder, Fitting, Turn, VideoEntry};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::choices::{Choices, Limit};
use crate::edits::Edits;
use crate::presets::{self, Listed};

/// A size chosen for one video.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OwnSize {
    /// That of its picture.
    Original,
    /// Within this width and height.
    Within(u32, u32),
}

/// The choices for one video. `None` is as for all.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OwnChoices {
    /// Files have its id. One that is gone is none.
    #[serde(serialize_with = "write_id", deserialize_with = "read_id")]
    pub preset: Option<Rc<Listed>>,
    pub size: Option<OwnSize>,
    pub limit: Option<Limit>,
    pub fitting: Option<Fitting>,
    /// How far the picture turns, and whether left and right change places
    /// after that. `None` is as it came.
    pub turn: Option<(Turn, bool)>,
    /// Its black borders go.
    pub is_trimmed: bool,
    /// Indexes of the sounds and subtitles that stay behind. `None` is as it came.
    pub left_out: Option<BTreeSet<u32>>,
}

fn write_id<S: Serializer>(preset: &Option<Rc<Listed>>, to: S) -> Result<S::Ok, S::Error> {
    preset.as_ref().map(|preset| &preset.id).serialize(to)
}

fn read_id<'de, D: Deserializer<'de>>(from: D) -> Result<Option<Rc<Listed>>, D::Error> {
    let id = Option::<String>::deserialize(from)?;
    let found = id.and_then(|id| presets::find(&presets::folder(), &id).ok());
    Ok(found.map(Rc::new))
}

impl OwnChoices {
    /// `choices` as this video has them. What its preset does not say stays as
    /// for all, and so does the card that encodes.
    pub fn over<'all>(&self, choices: &'all Choices) -> Cow<'all, Choices> {
        if (&self.preset, self.size, self.limit, self.fitting) == (&None, None, None, None) {
            return Cow::Borrowed(choices);
        }
        let mut own = choices.clone();
        if let Some(preset) = &self.preset {
            // Taken as chosen by hand, for what this one does not say.
            own.preset = None;
            own.use_preset(Rc::clone(preset), &[]);
            if own.encoder == Encoder::Automatic {
                own.encoder = choices.encoder.clone();
            }
            if own.codec.is_some() {
                own.size = own.size.or(choices.size);
                own.rate = own.rate.or(choices.rate);
            }
            if own.limit == Limit::None {
                own.limit = choices.limit;
            }
        }
        match self.size {
            Some(OwnSize::Original) => own.size = None,
            Some(OwnSize::Within(width, height)) => own.size = Some((width, height)),
            None => {}
        }
        own.limit = self.limit.unwrap_or(own.limit);
        own.fitting = self.fitting.unwrap_or(own.fitting);
        Cow::Owned(own)
    }

    /// How the picture of a video that came with `edits` is turned and mirrored.
    pub fn turned(&self, edits: Option<&Edits>) -> (Turn, bool) {
        let came = edits.map_or((Turn::None, false), |edits| (edits.turn, edits.is_mirrored));
        self.turn.unwrap_or(came)
    }

    /// The sounds and subtitles that stay behind of a video that came with
    /// `edits`.
    pub fn left_out<'a>(&'a self, edits: Option<&'a Edits>) -> &'a BTreeSet<u32> {
        static NONE: BTreeSet<u32> = BTreeSet::new();
        let came = edits.map_or(&NONE, |edits| &edits.left_out);
        self.left_out.as_ref().unwrap_or(came)
    }

    /// Change `video`, which has the changes it came with. `inside` is its
    /// picture without borders, where it has some.
    pub fn apply(&self, video: &mut VideoEntry, inside: Option<Crop>) {
        // Each clip of several is changed by itself.
        if video.film.is_some() {
            return;
        }
        if let Some(left_out) = &self.left_out {
            video.clip.left_out.clone_from(left_out);
        }
        if let Some((turn, is_mirrored)) = self.turn {
            (video.clip.turn, video.clip.is_mirrored) = (turn, is_mirrored);
        }
        if self.is_trimmed && video.clip.crop.is_none() {
            video.clip.crop = inside;
            video.clip.is_borderless = true;
        }
    }

    /// The same for another video, which keeps the sounds and subtitles chosen
    /// for it.
    pub fn shared_with(&self, other: &Self) -> Self {
        Self {
            left_out: other.left_out.clone(),
            ..self.clone()
        }
    }
}

/// Something to do to the choices for one video.
#[derive(Clone)]
pub struct OwnChange(Rc<dyn Fn(&mut OwnChoices)>);

impl OwnChange {
    pub fn new(change: impl Fn(&mut OwnChoices) + 'static) -> Self {
        Self(Rc::new(change))
    }

    pub fn apply(&self, own: &mut OwnChoices) {
        (self.0)(own);
    }
}

impl fmt::Debug for OwnChange {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("OwnChange").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use big_media_convert::PictureCodec;

    use super::*;
    use big_media_convert::names::TARGETS;

    #[test]
    fn a_video_has_what_it_says_and_the_rest_as_for_all() {
        let all = Choices {
            encoder: Encoder::Card("/dev/dri/renderD128".into()),
            size: Some((1280, 720)),
            limit: Limit::Place(&TARGETS[0]),
            ..Choices::default()
        };
        assert_eq!(*OwnChoices::default().over(&all), all);
        let preset = presets::find(Path::new("/none"), "archive-av1").unwrap();
        let own = OwnChoices {
            preset: Some(Rc::new(preset)),
            limit: Some(Limit::None),
            ..OwnChoices::default()
        };
        let own = own.over(&all);
        assert_eq!(own.codec, Some(PictureCodec::Av1));
        assert_eq!((own.size, own.limit), (all.size, Limit::None));
        assert_eq!(own.encoder, all.encoder);
        let large = OwnChoices {
            size: Some(OwnSize::Original),
            ..OwnChoices::default()
        };
        assert_eq!(large.over(&all).size, None);
        assert_eq!(large.over(&all).limit, all.limit);
    }
}
