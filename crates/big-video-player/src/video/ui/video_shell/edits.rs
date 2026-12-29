//! The player's changes in the terms of the video converter, which makes them
//! part of a new video. No GTK.

use std::ops::Sub;

use big_media_convert::{Crop, Look, PictureEffect, Turn};
use big_media_runtime::audio_effects::parse_eq_bands;
use big_video_converter::Edits;

use super::adjustments::Adjustment;
use crate::video::ui::filters::{
    ShaderEffects, colortemp_vf, effect_entry, picture_effect, sharpen_at, temperature_kelvin,
    temperature_position,
};
use crate::video::ui::media_adjust::{CropMargins, brightness_of, source_colors_of};
use big_media_runtime::player::mpv_backend::MpvBackend;

/// The size of the coded picture, and how many degrees clockwise its file turns
/// it: what `MpvBackend::source_frame` tells.
pub(in crate::video::ui) type Frame = (i64, i64, i64);

/// What a new video takes of `changes` and of the effects mpv runs before and
/// after its filters, for a video of `frame`.
pub(in crate::video::ui) fn edits_of(
    changes: &[Adjustment],
    (smooth_gradients, sharpness): ShaderEffects,
    is_steady: bool,
    frame: Frame,
) -> Edits {
    let mut look = Look {
        is_steady,
        ..Look::NONE
    };
    look.effects.extend(smooth_gradients);
    let mut edits = Edits::NONE;
    let mut drawn = Drawn {
        crop: None,
        is_mirrored: false,
        is_upside_down: false,
        turn: 0,
    };
    for change in changes {
        match change {
            Adjustment::Picture(levels) => {
                [
                    look.contrast,
                    look.brightness,
                    look.gamma,
                    look.saturation,
                    look.hue,
                ] = levels.map(level);
            }
            Adjustment::Temperature(entry) => {
                look.temperature = Some(temperature_kelvin(temperature_position(entry)));
            }
            Adjustment::Crop { crop, .. } => drawn.crop = rectangle(crop),
            Adjustment::Rotation(degrees) => drawn.turn = *degrees,
            Adjustment::Flip {
                horizontal,
                vertical,
            } => {
                drawn.is_mirrored = *horizontal;
                drawn.is_upside_down = *vertical;
            }
            Adjustment::VideoEffects(entries) => {
                let effects = entries.iter().filter_map(|entry| picture_effect(entry));
                look.effects.extend(effects);
            }
            Adjustment::Equalizer { bands, .. } => edits.equalizer = Some(parse_eq_bands(bands)),
            Adjustment::AudioDelay(seconds) => edits.sound_delay = *seconds,
            Adjustment::SourceColors(index) => edits.brightness = brightness_of(*index),
            Adjustment::Zoom { .. }
            | Adjustment::Speed(_)
            | Adjustment::SubtitleDelay(_)
            | Adjustment::ImageEnhancement(_)
            | Adjustment::Sharpness(_)
            | Adjustment::SmoothGradients(_)
            | Adjustment::SleepTimer(_) => {}
        }
    }
    look.effects.extend(sharpness);
    edits.look = look;
    (edits.crop, edits.turn, edits.is_mirrored) = drawn.as_converted(frame);
    edits
}

/// What makes the player show `edits` of a video of `frame`, all but the parts
/// to keep, a steadier picture and the sound beside its delay: [`edits_of`]
/// backwards. The crop comes last, since turning the picture sets it again.
pub(in crate::video::ui) fn changes_of(edits: &Edits, frame: Frame) -> Vec<Adjustment> {
    let look = &edits.look;
    let mut changes = Vec::new();
    let colors = source_colors_of(edits.brightness);
    if colors != 0 {
        changes.push(Adjustment::SourceColors(colors));
    }
    let levels = [
        look.contrast,
        look.brightness,
        look.gamma,
        look.saturation,
        look.hue,
    ];
    if levels != [0; 5] {
        changes.push(Adjustment::Picture(levels.map(i64::from)));
    }
    if let Some(kelvin) = look.temperature {
        let label = MpvBackend::TEMPERATURE_VF_LABEL;
        let graph = colortemp_vf(kelvin);
        changes.push(Adjustment::Temperature(format!("@{label}:lavfi=[{graph}]")));
    }
    let mut entries = Vec::new();
    for effect in &look.effects {
        match *effect {
            PictureEffect::SmoothGradients => changes.push(Adjustment::SmoothGradients(true)),
            PictureEffect::Sharpness(percent) => {
                changes.push(Adjustment::Sharpness(sharpen_at(percent)));
            }
            effect => entries.extend(effect_entry(effect)),
        }
    }
    if !entries.is_empty() {
        changes.push(Adjustment::VideoEffects(entries));
    }
    if edits.sound_delay != 0.0 {
        changes.push(Adjustment::AudioDelay(edits.sound_delay));
    }
    let drawn = Drawn::showing(edits, frame);
    if drawn.is_mirrored || drawn.is_upside_down {
        changes.push(Adjustment::Flip {
            horizontal: drawn.is_mirrored,
            vertical: drawn.is_upside_down,
        });
    }
    if drawn.turn != 0 {
        changes.push(Adjustment::Rotation(drawn.turn));
    }
    if let Some([left, top, width, height]) = drawn.crop {
        changes.push(Adjustment::Crop {
            margins: CropMargins::default(),
            crop: format!("{width}x{height}+{left}+{top}"),
        });
    }
    changes
}

/// One of mpv's picture controls, -100 to 100.
fn level(value: i64) -> i8 {
    value.clamp(-100, 100) as i8
}

/// Left, top, width and height, in pixels.
pub(in crate::video::ui) type Rectangle = [i64; 4];

/// mpv's `video-crop`, `WxH+X+Y`.
fn rectangle(crop: &str) -> Option<Rectangle> {
    let (size, offset) = crop.split_once('+')?;
    let (width, height) = size.split_once('x')?;
    let (left, top) = offset.split_once('+')?;
    let number = |text: &str| text.parse().ok();
    Some([number(left)?, number(top)?, number(width)?, number(height)?])
}

/// Where `rectangle` of a picture of `width` by `height` lies once the picture
/// is turned `degrees` clockwise.
pub(in crate::video::ui) fn turned<T: Copy + Sub<Output = T>>(
    [left, top, across, down]: [T; 4],
    (width, height): (T, T),
    degrees: i64,
) -> [T; 4] {
    match degrees.rem_euclid(360) {
        90 => [height - top - down, left, down, across],
        180 => [width - left - across, height - top - down, across, down],
        270 => [top, width - left - across, down, across],
        _ => [left, top, across, down],
    }
}

/// How many degrees clockwise `turn` turns a picture.
pub(in crate::video::ui) fn degrees_of(turn: Turn) -> i64 {
    match turn {
        Turn::None => 0,
        Turn::Right => 90,
        Turn::Half => 180,
        Turn::Left => 270,
    }
}

/// How the player draws a picture: it mirrors the coded picture, crops that and
/// turns it last, as its file and then the person say.
struct Drawn {
    crop: Option<Rectangle>,
    is_mirrored: bool,
    is_upside_down: bool,
    /// Degrees clockwise.
    turn: i64,
}

impl Drawn {
    /// [`Self::as_converted`] backwards.
    fn showing(edits: &Edits, (width, height, file_turn): Frame) -> Self {
        let turn = degrees_of(edits.turn);
        let is_quarter = (file_turn + turn).rem_euclid(180) != 0;
        let mut drawn = Self {
            crop: None,
            is_mirrored: edits.is_mirrored && !is_quarter,
            is_upside_down: edits.is_mirrored && is_quarter,
            turn,
        };
        let upright = if file_turn.rem_euclid(180) == 0 {
            (width, height)
        } else {
            (height, width)
        };
        drawn.crop = edits.crop.map(|crop| {
            let sides = [crop.left, crop.top, crop.width, crop.height];
            drawn.mirrored(
                turned(sides.map(i64::from), upright, -file_turn),
                (width, height),
            )
        });
        drawn
    }

    /// Where `rectangle` of a picture of `width` by `height` lies once it is
    /// mirrored as this one is, or the other way around.
    fn mirrored(
        &self,
        [left, top, across, down]: Rectangle,
        (width, height): (i64, i64),
    ) -> Rectangle {
        [
            if self.is_mirrored {
                width - left - across
            } else {
                left
            },
            if self.is_upside_down {
                height - top - down
            } else {
                top
            },
            across,
            down,
        ]
    }

    /// The same for the converter, which starts from the picture as its file
    /// turns it, crops that, turns it and mirrors it last.
    fn as_converted(&self, (width, height, file_turn): Frame) -> (Option<Crop>, Turn, bool) {
        let size = (width, height);
        let crop = self.crop.and_then(|crop| {
            let [left, top, across, down] = turned(self.mirrored(crop, size), size, file_turn);
            let pixels = |count: i64| u32::try_from(count).ok();
            Some(Crop {
                left: pixels(left)?,
                top: pixels(top)?,
                width: pixels(across)?,
                height: pixels(down)?,
            })
        });
        // Mirroring before a quarter turn turns upside down after it.
        let is_quarter = (file_turn + self.turn).rem_euclid(180) != 0;
        let (is_mirrored, is_upside_down) = if is_quarter {
            (self.is_upside_down, self.is_mirrored)
        } else {
            (self.is_mirrored, self.is_upside_down)
        };
        // Upside down is half a turn, mirrored.
        let half = if is_upside_down { 180 } else { 0 };
        let turn = turn_by(self.turn + half);
        (crop, turn, is_mirrored != is_upside_down)
    }
}

/// A turn by `degrees` clockwise, which are quarters of one.
pub(in crate::video::ui) fn turn_by(degrees: i64) -> Turn {
    match degrees.rem_euclid(360) {
        90 => Turn::Right,
        180 => Turn::Half,
        270 => Turn::Left,
        _ => Turn::None,
    }
}

#[cfg(test)]
mod tests {
    use big_media_convert::{Brightness, PictureEffect};

    use super::*;
    use crate::video::ui::media_adjust::CropMargins;

    /// mpv's own order: contrast, brightness, gamma, saturation, hue; smooth
    /// gradients before the filters and sharpness after them.
    #[test]
    fn a_new_video_has_the_changes_the_player_shows() {
        let changes = [
            Adjustment::SourceColors(1),
            Adjustment::Picture([-5, 10, 20, 35, 0]),
            Adjustment::Crop {
                margins: CropMargins::default(),
                crop: "1920x800+0+140".into(),
            },
            Adjustment::Rotation(-90),
            Adjustment::VideoEffects(vec![
                "@gblur:lavfi=[gblur=sigma=5.0]".into(),
                "@colorize:lavfi=[colorize=hue=120]".into(),
            ]),
            Adjustment::AudioDelay(0.25),
            Adjustment::Equalizer {
                bands: "1;-2.5;0;0;0;0;0;0;0;12".into(),
                preset: String::new(),
            },
            Adjustment::Speed(1.5),
        ];
        let shader = (
            Some(PictureEffect::SmoothGradients),
            Some(PictureEffect::Sharpness(50.0)),
        );
        let expected = Edits {
            crop: Some(Crop {
                left: 0,
                top: 140,
                width: 1920,
                height: 800,
            }),
            turn: Turn::Left,
            brightness: Brightness::Pq,
            look: Look {
                effects: vec![
                    PictureEffect::SmoothGradients,
                    PictureEffect::Blur(5.0),
                    PictureEffect::Sharpness(50.0),
                ],
                contrast: -5,
                brightness: 10,
                gamma: 20,
                saturation: 35,
                is_steady: true,
                ..Look::NONE
            },
            sound_delay: 0.25,
            equalizer: Some([1.0, -2.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 12.0]),
            ..Edits::NONE
        };
        assert_eq!(edits_of(&changes, shader, true, (1920, 1080, 0)), expected);
    }

    /// Every change a video can have shows as itself.
    #[test]
    fn changes_shown_are_read_back() {
        let effects = [
            PictureEffect::SmoothGradients,
            PictureEffect::Vignette,
            PictureEffect::Monochrome,
            PictureEffect::Vintage,
            PictureEffect::CrossProcess,
            PictureEffect::Negative,
            PictureEffect::Mosaic(18),
            PictureEffect::Blur(5.5),
            PictureEffect::MotionTrail(0.97),
            PictureEffect::ReduceGrain(4.5),
            PictureEffect::Sharpness(35.0),
        ];
        let turns = [Turn::None, Turn::Right, Turn::Half, Turn::Left];
        for case in 0..32_usize {
            let edits = Edits {
                crop: (case & 1 == 0).then_some(Crop {
                    left: 10,
                    top: 20,
                    width: 300,
                    height: 400,
                }),
                turn: turns[case / 2 % 4],
                is_mirrored: case & 8 != 0,
                brightness: Brightness::Hlg,
                look: Look {
                    effects: effects.to_vec(),
                    temperature: Some(5100.0),
                    brightness: 1,
                    contrast: -2,
                    saturation: 3,
                    gamma: -4,
                    hue: 5,
                    ..Look::NONE
                },
                sound_delay: -0.5,
                ..Edits::NONE
            };
            let frame = (1920, 1080, if case & 16 == 0 { 0 } else { 90 });
            let shader = (Some(effects[0]), Some(effects[10]));
            let shown = changes_of(&edits, frame);
            assert_eq!(edits_of(&shown, shader, false, frame), edits, "case {case}");
        }
        assert_eq!(changes_of(&Edits::NONE, (1920, 1080, 90)), []);
    }

    /// Pixels of a picture of 3 by 2, by what each program does to it.
    #[test]
    fn the_converter_draws_what_the_player_does() {
        type Pixels = Vec<Vec<u8>>;
        const CODED: [[u8; 3]; 2] = [[1, 2, 3], [4, 5, 6]];
        fn turned(mut picture: Pixels, degrees: i64) -> Pixels {
            for _ in 0..degrees.rem_euclid(360) / 90 {
                let columns = 0..picture[0].len();
                picture = columns
                    .map(|column| picture.iter().rev().map(|row| row[column]).collect())
                    .collect();
            }
            picture
        }
        fn mirrored(mut picture: Pixels) -> Pixels {
            for row in &mut picture {
                row.reverse();
            }
            picture
        }
        fn cropped(picture: &Pixels, [left, top, width, height]: [usize; 4]) -> Pixels {
            let rows = picture[top..top + height].iter();
            rows.map(|row| row[left..left + width].to_vec()).collect()
        }

        for case in 0..64_i64 {
            let (file_turn, turn) = (case % 4 * 90, case / 4 % 4 * 90);
            let (is_mirrored, is_upside_down) = (case & 16 != 0, case & 32 != 0);
            let mut shown = CODED.map(Vec::from).to_vec();
            if is_mirrored {
                shown = mirrored(shown);
            }
            if is_upside_down {
                shown.reverse();
            }
            let shown = turned(cropped(&shown, [1, 0, 2, 1]), file_turn + turn);

            let drawn = Drawn {
                crop: Some([1, 0, 2, 1]),
                is_mirrored,
                is_upside_down,
                turn,
            };
            let (crop, turn, is_mirrored) = drawn.as_converted((3, 2, file_turn));
            let crop = crop.unwrap();
            let sides = [crop.left, crop.top, crop.width, crop.height];
            let upright = turned(CODED.map(Vec::from).to_vec(), file_turn);
            let degrees = match turn {
                Turn::None => 0,
                Turn::Right => 90,
                Turn::Half => 180,
                Turn::Left => 270,
            };
            let mut made = turned(cropped(&upright, sides.map(|side| side as usize)), degrees);
            if is_mirrored {
                made = mirrored(made);
            }
            assert_eq!(made, shown, "case {case}");
        }
    }
}
