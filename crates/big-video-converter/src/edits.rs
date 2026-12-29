//! The changes to a video that come from the player or the editor, and the
//! messages between the editor and the list.

use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use big_audio_effects::equalizer::EQ_BAND_COUNT;
use big_media_app::files::file_name;
use big_media_convert::{
    Brightness, Clip, Cover, Crop, Cut, Effects, Look, Music, Noise, Overlay, Turn, VideoEntry,
    VideoSource,
};
use big_media_data::i18n::ni18n;
use gtk::gio;
use serde::{Deserialize, Serialize};

use crate::joined::Joined;
use crate::kept::KeptEdit;
use crate::on_top::OnTop;
use crate::title::Title;

/// The window in which a person edits, one video at a time.
#[derive(Clone, Copy, Debug)]
pub struct Editor {
    /// Change a video of the list.
    pub edit: fn(&gtk::Application, EditRequest),
    /// Offer the edits kept to go on with, and begin others.
    pub start: fn(&gtk::Application, StartRequest),
    /// Hear of the video it changes.
    pub tell: fn(News),
}

/// What the list knows of the video in the editor.
#[derive(Debug, Clone, PartialEq)]
pub struct News {
    /// What the person called it.
    pub name: Option<String>,
    /// Where the new video is.
    pub saving: Saving,
    /// Writing the last change to the disk failed.
    pub is_unkept: bool,
    /// The title of the edit that is deleted once this video is changed.
    pub making_way: Option<String>,
}

/// How far the video in the editor is on its way to a file.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Saving {
    /// It was not saved since it was last told of.
    No,
    /// So much of it is written, from 0 to 1.
    Running(f64),
    /// The file is there, and the person was not told where yet.
    Ready,
}

/// A video of the list to change.
pub struct EditRequest {
    /// As it is already.
    pub video: Edited,
    /// The second to show first.
    pub position: f64,
    /// The person goes back to the list with it, where they chose it.
    pub is_from_list: bool,
    /// Takes all of it again after each change.
    pub changed: Box<dyn Fn(Edited)>,
    /// Asks over this window how to save it, or tells how that goes.
    pub save: Box<dyn Fn(&gtk::Window)>,
    /// The person leaves it for the edits kept, which are asked for.
    pub home: Box<dyn Fn()>,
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

/// The edits kept, for a person to go on with one or begin another.
pub struct StartRequest {
    /// The one changed last comes first.
    pub kept: Vec<KeptEdit>,
    /// What to begin another with, if anything.
    pub files: Vec<PathBuf>,
    /// The list is on screen, to go back to.
    pub is_from_list: bool,
    /// Takes what the person chose, and has the editor change it.
    pub begin: Box<dyn Fn(Begun)>,
    /// Takes the [`KeptEdit::id`] of one the person deleted.
    pub forget: Box<dyn Fn(u64)>,
    /// Told once the editor is gone.
    pub closed: Box<dyn Fn()>,
    /// Cancelled when the list takes no video.
    pub over: gio::Cancellable,
}

impl fmt::Debug for StartRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StartRequest")
            .field("kept", &self.kept)
            .finish_non_exhaustive()
    }
}

/// What a person edits next.
#[derive(Debug)]
pub enum Begun {
    /// The edit with this [`KeptEdit::id`].
    Kept(u64),
    /// A video put together just now.
    New(Box<Edited>),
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
    /// The song heard through all of it.
    pub music: Option<Music>,
    /// What its files hold, in order. The list has none before it read them, and
    /// keeps what it knows when it is given none.
    pub sources: Vec<Arc<VideoSource>>,
}

impl Edited {
    /// Whether `other` is the same video, whatever is known of its files.
    #[must_use]
    pub fn is_same(&self, other: &Self) -> bool {
        self.path == other.path
            && self.edits == other.edits
            && self.joined == other.joined
            && self.music == other.music
    }
}

/// What the names of files cannot have here or on a pen drive.
const KEPT_FROM_NAMES: &str = "/\\:*?\"<>|";

/// Bytes of the opening words that name a video.
const MOST_OF_TITLE: usize = 80;

/// The name of the file at `path`, with which a video begins, and how many
/// `more` there are.
#[must_use]
pub fn title(path: &Path, more: usize) -> String {
    let name = file_name(path);
    if more == 0 {
        return name;
    }
    let told = ni18n(
        "{name} and {count} more",
        "{name} and {count} more",
        more as u64,
    );
    told.replace("{count}", &more.to_string())
        .replace("{name}", &name)
}

/// That of the edits kept before they had one.
fn volume_as_it_is() -> f64 {
    Edits::NONE.volume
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
    /// Clean the voice, in the place of what the converter does for all videos.
    #[serde(default)]
    pub noise: Option<Noise>,
    /// Lift quiet parts, by 0 to 1, in the place of what the converter does.
    #[serde(default)]
    pub compressor: Option<f64>,
    /// Bring the sound to the volume of the other videos.
    #[serde(default)]
    pub standard_volume: bool,
    /// 1 leaves the volume of the sound as it is, 0 takes the sound away.
    #[serde(default = "volume_as_it_is")]
    pub volume: f64,
    /// Level in dB wanted at each band, in the place of the converter's own
    /// equalizer.
    pub equalizer: Option<[f64; EQ_BAND_COUNT]>,
    /// Indexes of the sounds and subtitles that stay behind. Of the sounds of a
    /// clip in a film, the first of the others is heard.
    #[serde(default)]
    pub left_out: BTreeSet<u32>,
    /// The parts to keep, joined. Empty keeps all of it.
    pub cuts: Vec<Cut>,
    /// The words over its picture; the last ones are above the others.
    #[serde(default)]
    pub titles: Vec<Title>,
    /// What is hidden in its picture.
    #[serde(default)]
    pub covers: Vec<Cover>,
    /// The photos and marks over it, under the titles.
    #[serde(default)]
    pub on_top: Vec<OnTop>,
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
        noise: None,
        compressor: None,
        standard_volume: false,
        volume: 1.0,
        equalizer: None,
        left_out: BTreeSet::new(),
        cuts: Vec::new(),
        titles: Vec::new(),
        covers: Vec::new(),
        on_top: Vec::new(),
    };

    /// Turn the picture a quarter more on screen, to the right or to the left.
    pub fn turn_by_quarter(&mut self, is_right: bool) {
        (self.turn, _) = quarter((self.turn, self.is_mirrored), is_right);
    }

    /// The first words over the picture, as a file can be called.
    pub(crate) fn opening_title(&self) -> Option<String> {
        let first = |one: &&Title, other: &&Title| one.shown.start.total_cmp(&other.shown.start);
        let title = self.titles.iter().min_by(first)?;
        let words = title.text.split(|one: char| {
            one.is_whitespace() || one.is_control() || KEPT_FROM_NAMES.contains(one)
        });
        let mut name = String::new();
        for word in words.filter(|word| !word.is_empty()) {
            if name.len() + word.len() > MOST_OF_TITLE {
                break;
            }
            if !name.is_empty() {
                name.push(' ');
            }
            name.push_str(word);
        }
        let name = name.trim_start_matches(['.', ' ']);
        (!name.is_empty()).then(|| name.to_owned())
    }

    /// Whether anything but the parts to keep changed.
    pub(crate) fn has_changes(&self) -> bool {
        *self
            != Self {
                cuts: self.cuts.clone(),
                ..Self::NONE
            }
    }

    /// Change `clip`, all but its sound and what goes over the picture.
    pub(crate) fn apply(&self, clip: &mut Clip) {
        clip.crop = self.crop;
        clip.turn = self.turn;
        clip.is_mirrored = self.is_mirrored;
        clip.brightness = self.brightness;
        clip.look = self.look.clone();
        clip.sound_delay = self.sound_delay;
        clip.left_out.clone_from(&self.left_out);
        clip.cuts.clone_from(&self.cuts);
        clip.covers.clone_from(&self.covers);
    }

    /// What is changed in the sound, all but its delay, over `converter`'s own.
    #[must_use]
    pub fn sound_over(&self, converter: &Effects) -> Effects {
        Effects {
            volume: self.volume,
            standard_volume: self.standard_volume,
            compressor: self.compressor.or(converter.compressor),
            noise: self.noise.or(converter.noise),
            equalizer: self.equalizer.unwrap_or(converter.equalizer),
            ..converter.clone()
        }
    }

    /// What goes over a picture of `size` pixels.
    fn overlays(&self, size: (u32, u32)) -> Vec<Overlay> {
        let on_top = self.on_top.iter().filter_map(|one| one.overlay(size));
        let titles = self.titles.iter().filter_map(|title| title.overlay(size));
        on_top.chain(titles).collect()
    }
}

/// Width and height of a picture of `size` once it is cropped and turned.
#[must_use]
pub fn changed_size(size: (u32, u32), crop: Option<Crop>, turn: Turn) -> (u32, u32) {
    let (width, height) = crop.map_or(size, |crop| (crop.width, crop.height));
    match turn {
        Turn::None | Turn::Half => (width, height),
        Turn::Right | Turn::Left => (height, width),
    }
}

/// Put what the `edits` of each clip of `video` have over its picture there. A
/// video alone, made of `source`, has it once that was read.
pub(crate) fn lay_over<'a>(
    video: &mut VideoEntry,
    source: Option<&VideoSource>,
    edits: impl Iterator<Item = &'a Edits>,
) {
    let whole = video.film.as_ref().map(|film| film.size);
    let alone = source.map(|source| changed_size(source.size(), video.clip.crop, video.clip.turn));
    let Some(size) = whole.or(alone) else {
        return;
    };
    let then = video.film.iter_mut().flat_map(|film| &mut film.then);
    for (clip, edits) in std::iter::once(&mut video.clip).chain(then).zip(edits) {
        clip.overlays = edits.overlays(size);
    }
}

/// Change the sound of each clip of `video` as its `edits` say. Where one has
/// something of its own in the place of what the whole video has, each has all.
pub(crate) fn change_sound<'a>(
    video: &mut VideoEntry,
    edits: impl Iterator<Item = &'a Edits> + Clone,
) {
    let mut whole = Effects::NONE;
    if edits.clone().any(|edits| {
        edits.equalizer.is_some() || edits.noise.is_some() || edits.compressor.is_some()
    }) {
        whole = std::mem::replace(&mut video.output.effects, whole);
        video.output.effects.standard_volume = whole.standard_volume;
    }
    let then = video.film.iter_mut().flat_map(|film| &mut film.then);
    for (clip, edits) in std::iter::once(&mut video.clip).chain(then).zip(edits) {
        clip.effects = edits.sound_over(&whole);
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
    use big_media_convert::{Film, FrameRate};

    use super::*;
    use crate::choices::Choices;
    use crate::title::TitleSize;

    #[test]
    fn first_words_can_name_file() {
        let title = |text: &str, start| Title {
            text: text.to_owned(),
            shown: Cut {
                start,
                stop: start + 1.0,
            },
            center: (0.5, 0.5),
            size: TitleSize::Medium,
            family: String::new(),
            color: [255; 3],
            has_band: false,
        };
        let long = "ação ".repeat(40);
        for (text, name) in [
            ("Nossas\nférias 24/12", Some("Nossas férias 24 12")),
            ("..", None),
            ("  ", None),
            ("../.Praia: 2024?", Some("Praia 2024")),
            (&long, Some(&long[..76])),
        ] {
            let edits = Edits {
                titles: vec![title("The End", 9.0), title(text, 1.0)],
                ..Edits::NONE
            };
            assert_eq!(edits.opening_title().as_deref(), name, "{text:?}");
        }
        assert_eq!(Edits::NONE.opening_title(), None);
    }

    /// What one clip has in the place of the converter's own leaves it to the
    /// other, and the volume of the whole video stays with the whole.
    #[test]
    fn each_clip_changes_its_sound() {
        let mut output = Choices::default().output(false);
        output.effects.equalizer = [-2.0; 10];
        output.effects.gate = Some(0.5);
        output.effects.standard_volume = true;
        let converter = output.effects.clone();
        let mut video = VideoEntry::new("beach.mp4".into(), output);
        video.film = Some(Film {
            then: vec![Clip::new("party.mp4".into())],
            size: (1920, 1080),
            rate: FrameRate {
                frames: 25,
                seconds: 1,
            },
        });
        let mut louder = Edits {
            volume: 1.5,
            ..Edits::NONE
        };
        change_sound(&mut video, [&Edits::NONE, &louder].into_iter());
        assert_eq!(video.output.effects, converter);
        assert_eq!(video.clip.effects, Effects::NONE);
        let then =
            |video: &VideoEntry| video.film.as_ref().expect("a film").then[0].effects.clone();
        assert_eq!(then(&video).volume, 1.5);

        louder.equalizer = Some([3.0; 10]);
        louder.compressor = Some(1.0);
        change_sound(&mut video, [&Edits::NONE, &louder].into_iter());
        let whole = Effects {
            standard_volume: true,
            ..Effects::NONE
        };
        assert_eq!(video.output.effects, whole);
        let first = Effects {
            standard_volume: false,
            ..converter
        };
        assert_eq!(video.clip.effects, first);
        let then = then(&video);
        assert_eq!((then.gate, then.compressor), (Some(0.5), Some(1.0)));
        assert_eq!((then.equalizer, then.volume), ([3.0; 10], 1.5));
    }

    /// Guards: persisted format: edits kept before there was a volume, a title,
    /// a cover or something on top.
    #[test]
    fn older_edits_are_read() {
        let mut kept = serde_json::to_value(Edits::NONE).expect("written");
        let fields = kept.as_object_mut().expect("fields");
        for later in [
            "volume",
            "titles",
            "covers",
            "on_top",
            "noise",
            "compressor",
            "standard_volume",
            "left_out",
        ] {
            fields.remove(later).expect("a field");
        }
        let read: Edits = serde_json::from_value(kept).expect("read");
        assert_eq!(read, Edits::NONE);
    }

    /// Four quarters are a whole turn, and one back undoes one.
    #[test]
    fn turn_goes_way_that_shows() {
        for start in [(Turn::None, false), (Turn::Right, true)] {
            let whole = (0..4).fold(start, |turn, _| quarter(turn, true));
            assert_eq!(whole, start);
            assert_eq!(quarter(quarter(start, true), false), start);
        }
        assert_eq!(quarter((Turn::None, false), true), (Turn::Right, false));
        assert_eq!(quarter((Turn::None, true), true), (Turn::Left, true));
    }
}
