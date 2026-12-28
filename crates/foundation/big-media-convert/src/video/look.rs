//! Changes to the picture itself: effects, light and colors.

use std::path::{Path, PathBuf};
use std::time::Duration;

use big_media_data::i18n::i18n;

use big_media_engines::media_files::extension;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::filters::invalid;
use crate::process::{Cancel, run_within};
use crate::render::ffmpeg;

/// Colors between two changes, with room for what each rounds.
const IN_RGB: &str = "format=gbrp16le";
/// Reading a table takes far less.
const READING_LIMIT: Duration = Duration::from_secs(20);

/// Changes to a picture, as the player shows them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Look {
    /// In the order they run, on the whole picture.
    pub effects: Vec<PictureEffect>,
    /// Color of the light, from 1000 to 40000 kelvin.
    pub temperature: Option<f64>,
    /// A file with a table of colors, `.cube` or `.3dl`.
    #[serde(with = "crate::paths::optional")]
    pub table: Option<PathBuf>,
    /// From -100 to 100, like the four after it; 0 changes nothing.
    pub brightness: i8,
    /// Distance from black.
    pub contrast: i8,
    /// -100 leaves no color.
    pub saturation: i8,
    /// Light in the middle tones.
    pub gamma: i8,
    /// Half a turn of the colors at each end.
    pub hue: i8,
    /// Take out the movement of a hand that held the camera.
    pub is_steady: bool,
}

/// An effect on a picture, with its level where it has one.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum PictureEffect {
    /// Grays, as if through a colored lens.
    Monochrome,
    /// Dark corners.
    Vignette,
    /// Old photograph.
    Vintage,
    /// Film developed in the wrong chemicals.
    CrossProcess,
    /// Dark for light, as on film.
    Negative,
    /// Hide the steps of a sky.
    SmoothGradients,
    /// Blocks of 4 to 64 pixels.
    Mosaic(u32),
    /// Over 1 to 20 pixels.
    Blur(f64),
    /// Part of the light that stays for the next frame, 0.8 to 0.99.
    MotionTrail(f64),
    /// From 1 to 8.
    ReduceGrain(f64),
    /// From 10 to 100.
    Sharpness(f64),
}

impl PictureEffect {
    /// Whether the picture cannot be seen under it as it was.
    fn takes_away(self) -> bool {
        match self {
            Self::Monochrome
            | Self::Vignette
            | Self::Vintage
            | Self::CrossProcess
            | Self::Negative
            | Self::Mosaic(_)
            | Self::Blur(_)
            | Self::MotionTrail(_) => true,
            Self::SmoothGradients | Self::ReduceGrain(_) | Self::Sharpness(_) => false,
        }
    }

    fn is_valid(self) -> bool {
        match self {
            Self::Monochrome
            | Self::Vignette
            | Self::Vintage
            | Self::CrossProcess
            | Self::Negative
            | Self::SmoothGradients => true,
            Self::Mosaic(side) => (4..=64).contains(&side),
            Self::Blur(pixels) => (1.0..=20.0).contains(&pixels),
            Self::MotionTrail(part) => (0.8..=0.99).contains(&part),
            Self::ReduceGrain(level) => (1.0..=8.0).contains(&level),
            Self::Sharpness(level) => (10.0..=100.0).contains(&level),
        }
    }

    /// Whether a frame depends on those before it.
    fn has_memory(self) -> bool {
        matches!(self, Self::MotionTrail(_) | Self::ReduceGrain(_))
    }

    fn filter(self) -> String {
        match self {
            Self::Monochrome => "monochrome".to_owned(),
            Self::Vignette => "vignette".to_owned(),
            Self::Vintage => "curves=preset=vintage".to_owned(),
            Self::CrossProcess => "curves=preset=cross_process".to_owned(),
            Self::Negative => "curves=preset=color_negative".to_owned(),
            Self::SmoothGradients => "deband".to_owned(),
            Self::Mosaic(side) => format!("pixelize=width={side}:height={side}"),
            Self::Blur(pixels) => format!("gblur=sigma={pixels}"),
            Self::MotionTrail(part) => format!("lagfun=decay={part}"),
            Self::ReduceGrain(level) => format!(
                "hqdn3d=luma_spatial={level}:chroma_spatial={}:luma_tmp={}",
                level * 0.75,
                level * 0.5
            ),
            Self::Sharpness(level) => format!("cas=strength={}", level / 100.0),
        }
    }
}

impl Look {
    /// The picture as it is.
    pub const NONE: Self = Self {
        effects: Vec::new(),
        temperature: None,
        table: None,
        brightness: 0,
        contrast: 0,
        saturation: 0,
        gamma: 0,
        hue: 0,
        is_steady: false,
    };

    pub(super) fn check(&self) -> Result<()> {
        let levels = [
            self.brightness,
            self.contrast,
            self.saturation,
            self.gamma,
            self.hue,
        ];
        let is_valid = levels.iter().all(|level| (-100..=100).contains(level))
            && self.effects.iter().all(|effect| effect.is_valid())
            && self
                .temperature
                .is_none_or(|kelvin| (1000.0..=40_000.0).contains(&kelvin));
        if is_valid { Ok(()) } else { Err(invalid()) }
    }

    /// Whether a filter it needs knows only 256 levels of each color.
    pub(super) fn is_coarse(&self) -> bool {
        self.is_steady || self.effects.contains(&PictureEffect::Vignette)
    }

    /// Whether some of the picture cannot be brought back from what it becomes.
    pub(super) fn takes_away(&self) -> bool {
        let levels = [self.brightness, self.contrast, self.saturation, self.gamma];
        self.table.is_some()
            || levels.iter().any(|level| level.unsigned_abs() >= 100)
            || self.effects.iter().any(|effect| effect.takes_away())
    }

    pub(super) fn has_memory(&self) -> bool {
        self.effects.iter().any(|effect| effect.has_memory())
    }

    pub(super) fn effects(&self) -> impl Iterator<Item = String> {
        self.effects.iter().map(|effect| effect.filter())
    }

    /// Name of the copy of [`Self::table`] in the folder FFmpeg runs in, where
    /// no letter of its path can mean something in a filter.
    pub(super) fn table_name(&self) -> Option<String> {
        let kind = extension(self.table.as_ref()?);
        Some(format!("colors.{}", kind.as_deref().unwrap_or("cube")))
    }

    /// Copy [`Self::table`] to its name in `folder`.
    pub(super) fn place_table(&self, folder: &Path) -> Result<()> {
        if let (Some(name), Some(table)) = (self.table_name(), &self.table) {
            std::fs::copy(table, folder.join(name))
                .map_err(|error| Error::reading(table, error))?;
        }
        Ok(())
    }

    /// The filters for light and colors, which leave pixels in RGB or in `deep`,
    /// a format of 10 bits: 8 would show steps where the contrast grew.
    ///
    /// mpv multiplies by the contrast, adds the brightness and then bends by the
    /// gamma, all in RGB. The first two are the same on brightness and color
    /// apart, a quarter of the work of a pass through RGB.
    pub(super) fn colors(&self, deep: &str) -> Vec<String> {
        let part = |level: i8| f64::from(level) / 100.0;
        let mut filters = Vec::new();
        let mut channels = Channels {
            gains: self.temperature.map_or([1.0; 3], light_of),
            ..Channels::SAME
        };
        let mut is_rgb = self.temperature.is_some();
        if let Some(name) = self.table_name() {
            filters.extend(channels.filter());
            filters.push(format!("{IN_RGB},lut3d=file={name}"));
            channels = Channels::SAME;
            is_rgb = true;
        }
        let contrast = 1.0 + part(self.contrast);
        let brightness = part(self.brightness);
        if self.saturation != 0 || self.hue != 0 {
            filters.extend(channels.filter());
            // mpv turns the colors the other way round.
            let (turn, amount) = (
                -180.0 * part(self.hue),
                contrast * (1.0 + part(self.saturation)),
            );
            filters.push(light(contrast, brightness, deep));
            filters.push(format!("hue=h={turn}:s={amount:.4}"));
            channels = Channels::SAME;
        } else if is_rgb || self.gamma != 0 {
            channels.contrast = contrast;
            channels.brightness = brightness;
        } else if self.contrast != 0 || self.brightness != 0 {
            filters.push(light(contrast, brightness, deep));
            filters.push(format!("hue=s={contrast:.4}"));
        }
        channels.power = 8_f64.powf(-part(self.gamma));
        filters.extend(channels.filter());
        filters
    }
}

/// The filters by which a player changes colors as the new video will by
/// [`Look::table`]. A path that is no text has none.
#[must_use]
pub fn table_filters(table: &Path) -> Option<String> {
    let path = escaped(&escaped(table.to_str()?, r"\':"), r"\'[],;");
    Some(format!("{IN_RGB},lut3d=file={path}"))
}

/// Refuse a file that cannot be [`Look::table`]. Blocks while FFmpeg reads it.
///
/// # Errors
///
/// The file is not there, FFmpeg finds no table of three colors in it or is not
/// installed, or `cancel` was asked for.
pub fn check_table(table: &Path, cancel: &Cancel) -> Result<()> {
    std::fs::metadata(table).map_err(|error| Error::reading(table, error))?;
    let refused = |details| {
        let message = i18n("It has no table of colors that can be used here.");
        Error::with_details(message, details)
    };
    let filters = table_filters(table).ok_or_else(|| refused(String::new()))?;
    let mut command = ffmpeg()?;
    command.args(["-f", "lavfi", "-i", "color=s=16x16", "-frames:v", "1"]);
    command.args(["-vf", &filters, "-f", "null", "-"]);
    match run_within(READING_LIMIT, cancel, command) {
        Ok(_) => Ok(()),
        Err(Error::Failed { details, .. }) => Err(refused(details)),
        Err(cancelled) => Err(cancelled),
    }
}

/// `text` with a backslash before each of the `special` letters in it.
fn escaped(text: &str, special: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for letter in text.chars() {
        if special.contains(letter) {
            escaped.push('\\');
        }
        escaped.push(letter);
    }
    escaped
}

/// The change of brightness alone. The filter takes the levels of a picture for
/// those of television, whatever the picture says.
fn light(contrast: f64, brightness: f64, deep: &str) -> String {
    format!(
        "scale=out_range=tv,format={deep},\
         lutyuv=y='minval+{contrast:.4}*(val-minval)+{brightness:.4}*(maxval-minval)'"
    )
}

/// What becomes of red, green and blue, each by itself.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Channels {
    gains: [f64; 3],
    contrast: f64,
    brightness: f64,
    power: f64,
}

impl Channels {
    const SAME: Self = Self {
        gains: [1.0; 3],
        contrast: 1.0,
        brightness: 0.0,
        power: 1.0,
    };

    fn filter(self) -> Option<String> {
        if self == Self::SAME {
            return None;
        }
        let [red, green, blue] = self.gains.map(|gain| {
            let level = format!(
                "clip(val/maxval*{:.6}+{:.4},0,1)",
                gain * self.contrast,
                self.brightness
            );
            if self.power == 1.0 {
                format!("maxval*{level}")
            } else {
                format!("maxval*pow({level},{:.6})", self.power)
            }
        });
        Some(format!("{IN_RGB},lutrgb=r='{red}':g='{green}':b='{blue}'"))
    }
}

/// Red, green and blue of the light of a black body, by Tanner Helland's
/// approximation, which FFmpeg's `colortemperature` uses as well.
fn light_of(kelvin: f64) -> [f64; 3] {
    let hundreds = kelvin / 100.0;
    let logarithm = |factor: f64, of: f64, less: f64| factor * of.ln() - less;
    let power = |factor: f64, exponent: f64| factor * (hundreds - 60.0).powf(exponent);
    let (red, green) = if hundreds <= 66.0 {
        (
            255.0,
            logarithm(99.470_802_586_1, hundreds, 161.119_568_166_1),
        )
    } else {
        (
            power(329.698_727_446, -0.133_204_759_2),
            power(288.122_169_528_3, -0.075_514_849_2),
        )
    };
    let blue = if hundreds >= 66.0 {
        255.0
    } else if hundreds <= 19.0 {
        0.0
    } else {
        logarithm(138.517_731_223_1, hundreds - 10.0, 305.044_792_730_7)
    };
    [red, green, blue].map(|level| (level / 255.0).clamp(0.0, 1.0))
}
