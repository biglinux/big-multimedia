//! The player's changes in the terms of the video converter, which makes them
//! part of a new video. No GTK.

use big_media_convert::{Crop, Look, Turn};
use big_media_runtime::audio_effects::parse_eq_bands;
use big_video_converter::Edits;

use super::adjustments::Adjustment;
use crate::video::ui::filters::{
    ShaderEffects, picture_effect, temperature_kelvin, temperature_position,
};
use crate::video::ui::media_adjust::brightness_of;

/// The size of the coded picture, and how many degrees clockwise its file turns
/// it: what `MpvBackend::source_frame` tells.
pub(super) type Frame = (i64, i64, i64);

/// What a new video takes of `changes` and of the effects mpv runs before and
/// after its filters, for a video of `frame`.
pub(super) fn edits_of(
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

/// One of mpv's picture controls, -100 to 100.
fn level(value: i64) -> i8 {
    value.clamp(-100, 100) as i8
}

/// Left, top, width and height, in pixels.
type Rectangle = [i64; 4];

/// mpv's `video-crop`, `WxH+X+Y`.
fn rectangle(crop: &str) -> Option<Rectangle> {
    let (size, offset) = crop.split_once('+')?;
    let (width, height) = size.split_once('x')?;
    let (left, top) = offset.split_once('+')?;
    let number = |text: &str| text.parse().ok();
    Some([number(left)?, number(top)?, number(width)?, number(height)?])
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
    /// The same for the converter, which starts from the picture as its file
    /// turns it, crops that, turns it and mirrors it last.
    fn as_converted(&self, (width, height, turned): Frame) -> (Option<Crop>, Turn, bool) {
        let crop = self.crop.and_then(|[mut left, mut top, across, down]| {
            // Where it lies in the picture that nobody mirrored.
            if self.is_mirrored {
                left = width - left - across;
            }
            if self.is_upside_down {
                top = height - top - down;
            }
            let [left, top, across, down] = match turned.rem_euclid(360) {
                90 => [height - top - down, left, down, across],
                180 => [width - left - across, height - top - down, across, down],
                270 => [top, width - left - across, down, across],
                _ => [left, top, across, down],
            };
            let pixels = |count: i64| u32::try_from(count).ok();
            Some(Crop {
                left: pixels(left)?,
                top: pixels(top)?,
                width: pixels(across)?,
                height: pixels(down)?,
            })
        });
        // Mirroring before a quarter turn turns upside down after it.
        let is_quarter = (turned + self.turn).rem_euclid(180) != 0;
        let (is_mirrored, is_upside_down) = if is_quarter {
            (self.is_upside_down, self.is_mirrored)
        } else {
            (self.is_mirrored, self.is_upside_down)
        };
        // Upside down is half a turn, mirrored.
        let half = if is_upside_down { 180 } else { 0 };
        let turn = match (self.turn + half).rem_euclid(360) {
            90 => Turn::Right,
            180 => Turn::Half,
            270 => Turn::Left,
            _ => Turn::None,
        };
        (crop, turn, is_mirrored != is_upside_down)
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
            ..Edits::NONE
        };
        assert_eq!(edits_of(&changes, shader, true, (1920, 1080, 0)), expected);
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
