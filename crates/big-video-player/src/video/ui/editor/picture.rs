//! Making mpv show the changes to a video, and reading back what the side's
//! rows, which drive mpv themselves, changed there.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use big_gtk_kit::timer::OnceTimer;
use big_media_convert::{
    Brightness, Cover, Effects, Look, Noise, PictureEffect, cover_filters, preview_filters,
    table_filters,
};
use big_media_data::settings::{Settings, keys};
use big_media_runtime::player::mpv_backend::MpvBackend;
use big_relm4_components::task::spawn_blocking_result;
use big_video_converter::Edits;

use super::tools::crop::Seen;
use crate::video::ui::filters::shader_effects;
use crate::video::ui::media_adjust::VideoTransformState;
use crate::video::ui::video_shell::adjustments::{Adjustment, detect};
use crate::video::ui::video_shell::edits::{Frame, changes_of, edits_of, turned};

/// The least that mpv adds to a volume, in dB.
const SILENT: f64 = -96.0;

/// How long a level of the sound rests before mpv makes its filters again,
/// which can be heard.
const LEVEL_RESTED: Duration = Duration::from_millis(300);

/// What mpv adds to a volume to have it be `level` times as loud, in dB.
pub(super) fn decibels(level: f64) -> f64 {
    (20.0 * level.log10()).max(SILENT)
}

/// The picture and the sound as mpv has them.
pub(super) struct Picture {
    /// Never saved: the player's equalizer is not that of the video edited.
    settings: Settings,
    pub(super) transform: VideoTransformState,
    frame: Option<Frame>,
    pixel_aspect: f64,
    /// No seek has ended since the size of the picture is known.
    is_first: bool,
    /// What mpv was asked to show last.
    shown: Edits,
    /// The table of `shown`, which goes to mpv once its file was found.
    table: Rc<RefCell<Option<PathBuf>>>,
    /// What it was asked to hide last.
    hidden: Vec<Cover>,
    /// The light and the colors as mpv told them right after that.
    told: (Look, Brightness),
    /// What the sound goes through, or will once its levels rest.
    heard: Effects,
    level_rests: OnceTimer,
}

impl Picture {
    /// Nothing shown yet, in the picture quality `player` has.
    pub(super) fn new(player: &Settings) -> Self {
        let settings = Settings::memory_only();
        settings.put_string(
            keys::RENDER_PROFILE,
            &player.get_string(keys::RENDER_PROFILE),
        );
        Self {
            settings,
            transform: VideoTransformState::default(),
            frame: None,
            pixel_aspect: 1.0,
            is_first: false,
            shown: Edits::NONE,
            table: Rc::default(),
            hidden: Vec::new(),
            told: (Look::NONE, Brightness::AsWritten),
            heard: Effects::NONE,
            level_rests: OnceTimer::new(),
        }
    }

    /// Forget the video, which shows as it came from here on.
    pub(super) fn clear(&mut self, mpv: &Arc<MpvBackend>) {
        self.show(Edits::NONE, mpv);
        self.hide(Vec::new(), mpv);
        self.frame = None;
    }

    /// Learn the size of the picture, once mpv knows it. Returns whether it was
    /// learned now.
    pub(super) fn measure(&mut self, mpv: &MpvBackend) -> bool {
        if self.frame.is_some() {
            return false;
        }
        self.frame = mpv.source_frame();
        self.is_first = self.frame.is_some();
        self.pixel_aspect = mpv.pixel_aspect();
        self.frame.is_some()
    }

    /// Whether mpv, at the end of the first seek, shows all of the picture though
    /// it was asked for a part. It does when asked while it opens the file, and
    /// obeys at the next seek.
    pub(super) fn misses_crop(&mut self, mpv: &MpvBackend) -> bool {
        std::mem::take(&mut self.is_first) && self.shown.crop.is_some() && mpv.shows_all()
    }

    /// The whole picture turned and mirrored as `edits` say, once its size is
    /// known.
    pub(super) fn seen(&self, edits: &Edits) -> Option<Seen> {
        let frame = self.frame?;
        Some(Seen::new(
            frame,
            self.pixel_aspect,
            edits.turn,
            edits.is_mirrored,
        ))
    }

    /// Show `edits`.
    pub(super) fn show(&mut self, edits: Edits, mpv: &Arc<MpvBackend>) {
        let Some(frame) = self.frame else {
            return;
        };
        let before = changes_of(&self.shown, frame);
        let after = changes_of(&edits, frame);
        if before != after {
            let apply = |change: &Adjustment, normal| {
                change.apply(normal, mpv, &self.settings, &self.transform);
            };
            for change in before.iter().filter(|change| !after.contains(change)) {
                let kind = std::mem::discriminant(change);
                let is_replaced = after
                    .iter()
                    .any(|other| std::mem::discriminant(other) == kind);
                // Another set of effects does not take the first one out.
                if !is_replaced || matches!(change, Adjustment::VideoEffects(_)) {
                    apply(change, true);
                }
            }
            for change in after.iter().filter(|change| !before.contains(change)) {
                apply(change, false);
            }
            // Turning the picture takes the crop away.
            if let Some(crop @ Adjustment::Crop { .. }) = after.last() {
                apply(crop, false);
            }
            self.told = self.read(mpv, frame);
        }
        if edits.look.table != self.shown.look.table {
            self.show_table(edits.look.table.as_deref(), mpv);
        }
        if edits.volume != self.shown.volume {
            mpv.set_volume_gain(decibels(edits.volume));
        }
        // mpv has the volume apart, after what the sound goes through.
        self.hear(
            Effects {
                volume: 1.0,
                ..edits.sound_over(&Effects::NONE)
            },
            mpv,
        );
        self.shown = edits;
    }

    /// Change the colors by this table. mpv would show nothing at all with one
    /// that is gone, which the row of the table tells.
    fn show_table(&self, table: Option<&Path>, mpv: &Arc<MpvBackend>) {
        self.table.replace(table.map(Path::to_owned));
        let Some((path, filters)) = table.and_then(|table| Some((table, table_filters(table)?)))
        else {
            mpv.vf_remove(MpvBackend::TABLE_VF_LABEL);
            return;
        };
        let path = path.to_owned();
        let (asked, wanted) = (path.clone(), Rc::clone(&self.table));
        let mpv = Arc::downgrade(mpv);
        // It may be on a drive that takes its time.
        spawn_blocking_result(
            move || path.is_file(),
            move |is_there| {
                let Some(mpv) = mpv.upgrade() else {
                    return;
                };
                if wanted.borrow().as_ref() != Some(&asked) {
                    return;
                }
                if is_there {
                    mpv.vf_append(MpvBackend::TABLE_VF_LABEL, &filters);
                } else {
                    mpv.vf_remove(MpvBackend::TABLE_VF_LABEL);
                }
            },
        );
    }

    /// Let the sound go through `effects`.
    fn hear(&mut self, effects: Effects, mpv: &Arc<MpvBackend>) {
        if self.heard == effects {
            return;
        }
        let is_level =
            effects != Effects::NONE && without_levels(&self.heard) == without_levels(&effects);
        let filters = filters_for(&effects);
        if let Some(noise) = effects.noise.filter(|_| is_level) {
            mpv.set_noise_strength(noise.model, noise.strength);
        }
        self.heard = effects;
        if is_level {
            let mpv = Arc::downgrade(mpv);
            self.level_rests.arm(LEVEL_RESTED, move || {
                if let Some(mpv) = mpv.upgrade() {
                    mpv.set_audio_filters(&filters);
                }
            });
        } else {
            self.level_rests.cancel();
            mpv.set_audio_filters(&filters);
        }
    }

    /// Hide what is under `covers`, and nothing else.
    pub(super) fn hide(&mut self, covers: Vec<Cover>, mpv: &MpvBackend) {
        let Some((width, height, degrees)) = self.frame.filter(|_| self.hidden != covers) else {
            return;
        };
        let coded: Vec<_> = covers
            .iter()
            .map(|cover| as_coded(cover, degrees))
            .collect();
        self.hidden = covers;
        let params = mpv.decoder_params();
        let pixels = if params.hw_pixel_format.is_empty() {
            params.pixel_format
        } else {
            params.hw_pixel_format
        };
        let side = |side: i64| u32::try_from(side).unwrap_or(0);
        match cover_filters(&coded, (side(width), side(height)), &pixels) {
            Some(filters) => {
                let filters = format!("{},{filters}", MpvBackend::YUV_OUT_GRAPH);
                mpv.vf_append(MpvBackend::COVERS_VF_LABEL, &filters);
            }
            None => mpv.vf_remove(MpvBackend::COVERS_VF_LABEL),
        }
    }

    /// The light and the colors, where they changed in mpv since they were
    /// last shown, and what alone changed in them.
    pub(super) fn changed(
        &mut self,
        mpv: &MpvBackend,
    ) -> Option<(Look, Brightness, Option<&'static str>)> {
        let read = self.read(mpv, self.frame?);
        if read == self.told {
            return None;
        }
        let level = (read.1 == self.told.1)
            .then(|| level_moved(&self.told.0, &read.0))
            .flatten();
        self.told.clone_from(&read);
        let (look, brightness) = read;
        self.shown.look = Look {
            is_steady: self.shown.look.is_steady,
            table: self.shown.look.table.take(),
            ..look
        };
        self.shown.brightness = brightness;
        Some((self.shown.look.clone(), brightness, level))
    }

    fn read(&self, mpv: &MpvBackend, frame: Frame) -> (Look, Brightness) {
        let changes = detect(mpv, &self.settings, &self.transform);
        let profile = self.settings.get_string(keys::RENDER_PROFILE);
        let edits = edits_of(&changes, shader_effects(mpv, &profile), false, frame);
        (edits.look, edits.brightness)
    }
}

/// `effects` with every level the same, so that two of them differ in which
/// filters they take.
fn without_levels(effects: &Effects) -> Effects {
    Effects {
        noise: effects.noise.map(|noise| Noise {
            strength: 1.0,
            ..noise
        }),
        compressor: effects.compressor.map(|_| 1.0),
        equalizer: [0.0; 10],
        ..effects.clone()
    }
}

/// mpv's audio filters for `effects`. Without the filter for the noise, all
/// else is heard.
fn filters_for(effects: &Effects) -> Vec<String> {
    if *effects == Effects::NONE {
        return Vec::new();
    }
    let filters = preview_filters(effects).or_else(|error| {
        log::warn!("the noise stays in what is heard: {error}");
        preview_filters(&Effects {
            noise: None,
            ..effects.clone()
        })
    });
    filters.unwrap_or_default()
}

/// `cover` on the picture before its file turns it by so many `degrees`.
fn as_coded(cover: &Cover, degrees: i64) -> Cover {
    let part =
        |left: f64, top: f64| turned([left, top, cover.width, cover.height], (1.0, 1.0), -degrees);
    let [.., width, height] = part(0.0, 0.0);
    let mut coded = Cover {
        width,
        height,
        ..cover.clone()
    };
    for place in &mut coded.places {
        [place.left, place.top, ..] = part(place.left, place.top);
    }
    coded
}

/// The one level that differs between two looks, if nothing else does: moving
/// it on is one change to the person.
fn level_moved(before: &Look, after: &Look) -> Option<&'static str> {
    let levels = |look: &Look| {
        [
            ("contrast", i32::from(look.contrast)),
            ("brightness", i32::from(look.brightness)),
            ("gamma", i32::from(look.gamma)),
            ("saturation", i32::from(look.saturation)),
            ("hue", i32::from(look.hue)),
            // One without a temperature has none to move.
            (
                "temperature",
                look.temperature.map_or(0, |kelvin| kelvin as i32),
            ),
        ]
    };
    let (before_levels, after_levels) = (levels(before), levels(after));
    let mut moved = before_levels
        .iter()
        .zip(&after_levels)
        .filter(|(before, after)| before != after)
        .map(|((name, _), _)| *name);
    let level = moved.next();
    if moved.next().is_some() {
        return None;
    }
    if before.effects == after.effects {
        return level;
    }
    if level.is_some() || before.effects.len() != after.effects.len() {
        return None;
    }
    let mut effects = before
        .effects
        .iter()
        .zip(&after.effects)
        .filter(|(before, after)| before != after);
    let effect = effects.next().and_then(|(before, after)| {
        (std::mem::discriminant(before) == std::mem::discriminant(after)).then(|| name_of(*before))
    });
    effect.filter(|_| effects.next().is_none())
}

fn name_of(effect: PictureEffect) -> &'static str {
    match effect {
        PictureEffect::Monochrome => "monochrome",
        PictureEffect::Vignette => "vignette",
        PictureEffect::Vintage => "vintage",
        PictureEffect::CrossProcess => "cross-process",
        PictureEffect::Negative => "negative",
        PictureEffect::Mosaic(_) => "mosaic",
        PictureEffect::Blur(_) => "blur",
        PictureEffect::MotionTrail(_) => "trail",
        PictureEffect::ReduceGrain(_) => "grain",
        PictureEffect::SmoothGradients => "gradients",
        PictureEffect::Sharpness(_) => "sharpness",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_level_moved_is_told() {
        let look = Look {
            contrast: 10,
            effects: vec![PictureEffect::Vignette, PictureEffect::Blur(2.0)],
            ..Look::NONE
        };
        let with = |change: fn(&mut Look)| {
            let mut changed = look.clone();
            change(&mut changed);
            level_moved(&look, &changed)
        };
        assert_eq!(with(|_| {}), None);
        assert_eq!(with(|look| look.contrast = 12), Some("contrast"));
        assert_eq!(
            with(|look| look.effects[1] = PictureEffect::Blur(3.0)),
            Some("blur")
        );
        assert_eq!(with(|look| look.effects.truncate(1)), None);
        assert_eq!(
            with(|look| {
                look.contrast = 0;
                look.hue = 5;
            }),
            None,
            "a ready look moves several"
        );
        assert_eq!(
            with(|look| {
                look.contrast = 0;
                look.effects[1] = PictureEffect::Blur(3.0);
            }),
            None
        );
        assert_eq!(
            with(|look| look.effects[1] = PictureEffect::Mosaic(8)),
            None
        );
    }
}
