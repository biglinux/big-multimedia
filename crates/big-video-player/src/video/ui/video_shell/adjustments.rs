//! "Active adjustments": every change from the normal picture and sound,
//! named in words. A small pill beside the header's settings button says
//! one is on (like the "No sound" pill), without covering the video; the
//! settings panel lists them, each with an undo arrow, and "Back to Normal".
//!
//! mpv (and, for the equalizer, `Settings`) stays the source of truth: the
//! list is re-read from it whenever the controls appear or a dialog closes.

use big_media_runtime::player::mpv_backend::filters::{vf_entries, vf_label};

use super::*;
use crate::video::ui::media_adjust::{CropMargins, source_color_names};

/// `vf` labels that are no effect of their own: flip, source colors and
/// temperature have their own chips, the YUV filter follows the effects, and
/// covers and the color table are the editor's.
const OWNED_VF_LABELS: [&str; 6] = [
    MpvBackend::COVERS_VF_LABEL,
    MpvBackend::FLIP_VF_LABEL,
    MpvBackend::SOURCE_COLORS_VF_LABEL,
    MpvBackend::YUV_OUT_VF_LABEL,
    MpvBackend::TEMPERATURE_VF_LABEL,
    MpvBackend::TABLE_VF_LABEL,
];

/// One change from normal, holding the value it replaced so undoing the
/// reset can put it back.
#[derive(Debug, Clone, PartialEq)]
pub enum Adjustment {
    SourceColors(usize),
    /// Contrast, brightness, gamma, saturation, hue.
    Picture([i64; 5]),
    /// The picture page's color temperature, as its `vf` entry.
    Temperature(String),
    Zoom {
        zoom: f64,
        panscan: f64,
    },
    Rotation(i64),
    Flip {
        horizontal: bool,
        vertical: bool,
    },
    Crop {
        margins: CropMargins,
        crop: String,
    },
    Speed(f64),
    AudioDelay(f64),
    SubtitleDelay(f64),
    Equalizer {
        bands: String,
        preset: String,
    },
    /// mpv's `sharpen`.
    Sharpness(f64),
    /// mpv's `deband` against the picture quality setting, which turns it on
    /// by itself at its highest.
    SmoothGradients(bool),
    /// `vf` entries from the Effects page, as `get_vf` lists them.
    VideoEffects(Vec<String>),
    /// The saved enlargement of a small video.
    ImageEnhancement(String),
    /// Seconds left; a timer is a plan, not a change, so "Back to Normal"
    /// leaves it.
    SleepTimer(u32),
}

fn changed(value: f64) -> bool {
    value.abs() > 1e-3
}

/// Every adjustment currently away from normal, in the order the chips show.
pub(in crate::video::ui) fn detect(
    mpv: &MpvBackend,
    settings: &Settings,
    transform: &media_adjust::VideoTransformState,
) -> Vec<Adjustment> {
    let mut found = Vec::new();
    let colors = transform.source_colors_index();
    if colors != 0 {
        found.push(Adjustment::SourceColors(colors));
    }
    let picture = [
        mpv.get_contrast(),
        mpv.get_brightness(),
        mpv.get_gamma(),
        mpv.get_saturation(),
        mpv.get_hue(),
    ];
    if picture.iter().any(|v| *v != 0) {
        found.push(Adjustment::Picture(picture));
    }
    let vf = mpv.get_vf();
    if let Some(entry) = vf_entries(&vf)
        .into_iter()
        .find(|entry| vf_label(entry) == Some(MpvBackend::TEMPERATURE_VF_LABEL))
    {
        found.push(Adjustment::Temperature(entry.to_owned()));
    }
    let (zoom, panscan) = (mpv.get_video_zoom(), mpv.get_panscan());
    if changed(zoom) || changed(panscan) {
        found.push(Adjustment::Zoom { zoom, panscan });
    }
    let rotation = mpv.get_video_rotate();
    if rotation != 0 {
        found.push(Adjustment::Rotation(rotation));
    }
    if transform.hflip() || transform.vflip() {
        found.push(Adjustment::Flip {
            horizontal: transform.hflip(),
            vertical: transform.vflip(),
        });
    }
    let crop = mpv.video_crop();
    if !crop.is_empty() && crop != "0x0+0+0" {
        found.push(Adjustment::Crop {
            margins: transform.crop_margins(),
            crop,
        });
    }
    let speed = mpv.get_speed();
    if changed(speed - 1.0) {
        found.push(Adjustment::Speed(speed));
    }
    let audio_delay = mpv.audio_delay();
    if changed(audio_delay) {
        found.push(Adjustment::AudioDelay(audio_delay));
    }
    let subtitle_delay = mpv.sub_delay();
    if changed(subtitle_delay) {
        found.push(Adjustment::SubtitleDelay(subtitle_delay));
    }
    let bands = settings.get_string(keys::EQ_BANDS);
    if big_media_runtime::audio_effects::parse_eq_bands(&bands)
        .iter()
        .any(|gain| changed(*gain))
    {
        found.push(Adjustment::Equalizer {
            bands,
            preset: settings.get_string(keys::EQ_PRESET),
        });
    }
    let sharpen = mpv.sharpen();
    if changed(sharpen) {
        found.push(Adjustment::Sharpness(sharpen));
    }
    let deband = mpv.deband();
    if deband != profile_debands(settings) {
        found.push(Adjustment::SmoothGradients(deband));
    }
    let effects: Vec<String> = vf_entries(&vf)
        .into_iter()
        .filter(|entry| vf_label(entry).is_some_and(|label| !OWNED_VF_LABELS.contains(&label)))
        .map(str::to_owned)
        .collect();
    if !effects.is_empty() {
        found.push(Adjustment::VideoEffects(effects));
    }
    let enhancement = crate::video::ui::filters::saved_enhancement(settings);
    if !enhancement.is_empty() {
        found.push(Adjustment::ImageEnhancement(enhancement));
    }
    found
}

/// The names of the sound changes only the player makes: neither converter
/// takes them, so a saved file is without them. `volume` is mpv's percent.
pub(super) fn player_only_sound(noise_reduced: bool, evened: bool, volume: f64) -> Vec<String> {
    let mut names = Vec::new();
    if noise_reduced {
        names.push(i18n("Background noise reduced"));
    }
    if evened {
        names.push(i18n("Even volume"));
    }
    let percent = volume.round();
    if percent > 100.0 {
        names.push(i18n("Volume at {percent}%").replace("{percent}", &format!("{percent:.0}")));
    }
    names
}

fn profile_debands(settings: &Settings) -> bool {
    MpvBackend::profile_debands(&settings.get_string(keys::RENDER_PROFILE))
}

fn seconds(value: f64) -> String {
    big_media_components::text::decimal_text(value.abs(), 1)
}

/// The one change by name, or how many there are; `None` when nothing changed.
pub(super) fn changes_summary(changes: &[&Adjustment]) -> Option<String> {
    match changes {
        [] => None,
        [only] => Some(only.label()),
        many => Some(
            ni18n("{n} change", "{n} changes", many.len() as u64)
                .replace("{n}", &many.len().to_string()),
        ),
    }
}

impl Adjustment {
    /// What the chip says, in words for people who never opened the dialog.
    pub(super) fn label(&self) -> String {
        match self {
            Self::SourceColors(index) => i18n("Video color: {name}").replace(
                "{name}",
                source_color_names().get(*index).map_or("", String::as_str),
            ),
            Self::Picture(_) => i18n("Picture adjusted"),
            Self::Temperature(entry)
                if crate::video::ui::filters::temperature_position(entry) < 0.0 =>
            {
                i18n("Warmer picture")
            }
            Self::Temperature(_) => i18n("Cooler picture"),
            Self::Zoom { zoom, .. } if changed(*zoom) => i18n("Zoom {percent}%")
                .replace("{percent}", &format!("{:.0}", 2_f64.powf(*zoom) * 100.0)),
            Self::Zoom { .. } => i18n("Picture enlarged to fill"),
            Self::Rotation(degrees) => {
                i18n("Rotated {degrees}°").replace("{degrees}", &degrees.to_string())
            }
            Self::Flip { .. } => i18n("Mirrored"),
            Self::Crop { .. } => i18n("Edges cut off"),
            Self::Speed(speed) => i18n("Speed {speed}×").replace(
                "{speed}",
                &big_media_components::player_chrome::speed_multiplier_text(*speed),
            ),
            Self::AudioDelay(delay) if *delay > 0.0 => {
                i18n("Sound {seconds} s late").replace("{seconds}", &seconds(*delay))
            }
            Self::AudioDelay(delay) => {
                i18n("Sound {seconds} s early").replace("{seconds}", &seconds(*delay))
            }
            Self::SubtitleDelay(delay) if *delay > 0.0 => {
                i18n("Subtitles {seconds} s late").replace("{seconds}", &seconds(*delay))
            }
            Self::SubtitleDelay(delay) => {
                i18n("Subtitles {seconds} s early").replace("{seconds}", &seconds(*delay))
            }
            Self::Equalizer { bands, .. } => i18n("Type of sound: {name}").replace(
                "{name}",
                &big_media_runtime::audio_effects::equalizer_preset_matching(bands)
                    .and_then(|index| {
                        big_media_runtime::audio_effects::equalizer_preset_names()
                            .get(index)
                            .copied()
                    })
                    .map_or_else(|| i18n("by hand"), i18n),
            ),
            Self::Sharpness(_) => i18n("Sharpness"),
            Self::SmoothGradients(true) => i18n("Smooth Gradients"),
            Self::SmoothGradients(false) => i18n("Smooth Gradients off"),
            Self::VideoEffects(_) => i18n("Video effects on"),
            Self::ImageEnhancement(_) => i18n("Picture enhanced"),
            Self::SleepTimer(secs) => {
                let at = glib::DateTime::now_local()
                    .and_then(|now| now.add_seconds(f64::from(*secs)))
                    .and_then(|at| at.format("%H:%M"))
                    .map_or_default(|at| at.to_string());
                i18n("Stops at {time}").replace("{time}", &at)
            }
        }
    }

    /// Whether it is a saved setting, kept for every video, rather than a
    /// change to the one playing.
    pub(super) fn is_kept(&self) -> bool {
        matches!(self, Self::Equalizer { .. } | Self::ImageEnhancement(_))
    }

    /// The `win.*` action that opens the section this chip belongs to.
    pub(super) fn section_action(&self) -> Option<&'static str> {
        match self {
            Self::SourceColors(_) => Some("win.show-hdr"),
            Self::Picture(_) | Self::Temperature(_) => Some("win.show-image-adjust"),
            Self::Zoom { .. } | Self::Rotation(_) | Self::Flip { .. } | Self::Crop { .. } => {
                Some("win.show-framing")
            }
            // The controls bar is where it is set.
            Self::Speed(_) => None,
            Self::SubtitleDelay(_) => Some("win.subtitle-sync"),
            Self::AudioDelay(_) => Some("win.audio-sync"),
            Self::Equalizer { .. } => Some("win.audio-options"),
            Self::Sharpness(_)
            | Self::SmoothGradients(_)
            | Self::VideoEffects(_)
            | Self::ImageEnhancement(_) => Some("win.filters"),
            Self::SleepTimer(_) => Some("win.sleep-timer"),
        }
    }

    /// Put this setting back to normal (`normal`) or to the value it held.
    /// The sleep timer is the shell's; it is cancelled there.
    pub(in crate::video::ui) fn apply(
        &self,
        normal: bool,
        mpv: &MpvBackend,
        settings: &Settings,
        transform: &media_adjust::VideoTransformState,
    ) {
        match self {
            Self::SourceColors(index) => {
                transform.select_source_colors(mpv, if normal { 0 } else { *index });
            }
            Self::Picture(values) => {
                let [contrast, brightness, gamma, saturation, hue] =
                    if normal { [0; 5] } else { *values };
                mpv.set_contrast(contrast);
                mpv.set_brightness(brightness);
                mpv.set_gamma(gamma);
                mpv.set_saturation(saturation);
                mpv.set_hue(hue);
            }
            Self::Zoom { zoom, panscan } => {
                mpv.set_video_zoom(if normal { 0.0 } else { *zoom });
                mpv.set_panscan(if normal { 0.0 } else { *panscan });
            }
            Self::Rotation(degrees) => {
                mpv.set_video_rotate(if normal { 0 } else { *degrees });
                transform.apply_crop(mpv);
            }
            Self::Flip {
                horizontal,
                vertical,
            } => transform.set_flip(mpv, !normal && *horizontal, !normal && *vertical),
            Self::Crop { margins, crop } => {
                transform.set_crop_margins(if normal {
                    CropMargins::default()
                } else {
                    *margins
                });
                mpv.set_video_crop(if normal { "" } else { crop });
            }
            Self::Speed(speed) => mpv.set_speed(if normal { 1.0 } else { *speed }),
            Self::AudioDelay(delay) => mpv.set_audio_delay(if normal { 0.0 } else { *delay }),
            Self::SubtitleDelay(delay) => mpv.set_sub_delay(if normal { 0.0 } else { *delay }),
            Self::Equalizer { bands, preset } => {
                if normal {
                    big_media_runtime::audio_effects::store_normal_equalizer(settings);
                } else {
                    let _ = settings.put_string(keys::EQ_BANDS, bands);
                    let _ = settings.put_string(keys::EQ_PRESET, preset);
                }
                big_media_runtime::audio_effects::apply_voice_change(settings, mpv);
            }
            Self::Temperature(entry) => {
                if normal {
                    mpv.vf_remove(MpvBackend::TEMPERATURE_VF_LABEL);
                } else {
                    mpv.vf_add_entry(entry);
                }
            }
            Self::Sharpness(value) => mpv.set_sharpen(if normal { 0.0 } else { *value }),
            Self::SmoothGradients(on) => mpv.set_deband(if normal {
                profile_debands(settings)
            } else {
                *on
            }),
            Self::VideoEffects(entries) => {
                for entry in entries {
                    if normal {
                        if let Some(label) = vf_label(entry) {
                            mpv.vf_remove(label);
                        }
                    } else {
                        mpv.vf_add_entry(entry);
                    }
                }
            }
            Self::ImageEnhancement(choice) => {
                crate::video::ui::filters::put_enhancement(
                    settings,
                    if normal { "" } else { choice },
                );
                crate::video::ui::filters::apply_saved_enhancement(mpv, settings);
            }
            Self::SleepTimer(_) => {}
        }
    }
}

impl VideoShell {
    /// Re-read the adjustments and update the header pill.
    pub(super) fn refresh_adjustments(&mut self) {
        let Some(mpv) = self.mpv.borrow().clone() else {
            return;
        };
        let mut found = detect(&mpv, &self.settings, &self.video_transform);
        if self.sleep_timer.is_armed() {
            found.push(Adjustment::SleepTimer(self.sleep_timer.remaining_secs()));
        }
        let names: Vec<String> = found.iter().map(Adjustment::label).collect();
        let text = changes_summary(&found.iter().collect::<Vec<_>>()).unwrap_or_default();
        let hint = i18n("Click to see or undo");
        self.adjustments_pill.set_label(&format!("● {text}"));
        self.adjustments_pill
            .set_tooltip_text(Some(&format!("{}\n{hint}", names.join("\n"))));
        // The label's dot would be read out; the name says the changes alone.
        self.adjustments_pill
            .reset_relation(gtk::AccessibleRelation::LabelledBy);
        self.adjustments_pill.update_property(&[
            gtk::accessible::Property::Label(&text),
            gtk::accessible::Property::Description(&hint),
        ]);
        // Without a video there is nothing it changes yet.
        self.adjustments_pill
            .set_visible(!found.is_empty() && mpv.get_current_file().is_some());
        if self.video_transform.source_colors_index() != 0 {
            self.hdr_hint.set_visible(false);
        }
        self.adjustments = found;
        self.show_new_look();
    }

    pub(super) fn apply_adjustments(&self, adjustments: &[Adjustment], normal: bool) {
        if let Some(mpv) = self.mpv.borrow().as_ref() {
            for adjustment in adjustments {
                adjustment.apply(normal, mpv, &self.settings, &self.video_transform);
            }
        }
    }

    /// Put `adjustments` back to normal at once, no question asked: the
    /// panel offers "Undo" until it closes.
    pub(super) fn reset_adjustments(
        &mut self,
        adjustments: Vec<Adjustment>,
        sender: &ComponentSender<Self>,
    ) {
        if adjustments.is_empty() {
            return;
        }
        self.apply_adjustments(&adjustments, true);
        self.last_reset = Some(adjustments);
        self.refresh_adjustments();
        self.refresh_panel_home(sender);
    }

    pub(super) fn restore_adjustments(
        &mut self,
        adjustments: &[Adjustment],
        sender: &ComponentSender<Self>,
    ) {
        self.apply_adjustments(adjustments, false);
        self.last_reset = None;
        self.refresh_adjustments();
        self.refresh_panel_home(sender);
    }

    /// HDR that does not say so plays grey and washed out, and nothing on
    /// screen tells why: 10-bit 4K frames with no color description are
    /// that case. Offer the fix in a header pill; apply it only on request.
    pub(super) fn suggest_hdr(&self, path: &str) {
        let Some(mpv) = self.mpv.borrow().clone() else {
            return;
        };
        let decoded = mpv.decoder_params();
        let undescribed_hdr = mpv.get_current_file().as_deref() == Some(path)
            && self.video_transform.source_colors_index() == 0
            // GPU decoding names the surface ("cuda") and puts the depth here.
            && [&decoded.pixel_format, &decoded.hw_pixel_format].iter().any(|format| {
                ["p10", "p12", "p010", "p016"]
                    .iter()
                    .any(|depth| format.contains(depth))
            })
            && decoded.gamma == "auto"
            && decoded.primaries == "auto"
            && decoded.width >= 3840.0;
        self.hdr_hint.set_visible(undescribed_hdr);
    }
}

#[cfg(test)]
mod tests {
    use super::{Adjustment, MpvBackend, player_only_sound, vf_entries, vf_label};

    /// Below the 6500 K daylight white is warmer, above it cooler.
    #[test]
    fn temperature_named_by_direction() {
        let cool =
            Adjustment::Temperature("@colortemp:lavfi=[colortemperature=temperature=9000]".into());
        let warm = Adjustment::Temperature(
            "@colortemp:lavfi=graph=%33%colortemperature=temperature=4000".into(),
        );
        assert_eq!(warm.label(), "Warmer picture");
        assert_eq!(cool.label(), "Cooler picture");
        assert_eq!(warm.section_action(), Some("win.show-image-adjust"));
    }

    /// The highest picture quality turns smooth gradients on by itself, so
    /// there on is normal.
    #[test]
    fn smooth_gradients_follow_the_picture_quality() {
        assert_eq!(
            MpvBackend::RENDER_PROFILES.map(MpvBackend::profile_debands),
            [false, false, true]
        );
        assert_eq!(
            Adjustment::SmoothGradients(false).label(),
            "Smooth Gradients off"
        );
    }

    #[test]
    fn player_only_sound_is_named() {
        assert_eq!(player_only_sound(false, false, 100.4), Vec::<String>::new());
        assert_eq!(
            player_only_sound(true, true, 130.0),
            ["Background noise reduced", "Even volume", "Volume at 130%"]
        );
    }

    #[test]
    fn labeled_entries_keep_quoted_commas() {
        let vf = "@denoise:lavfi=graph=%13%hqdn3d=4,eq=1,@big-flip:lavfi=graph=hflip,\
                  @source-colors:format=gamma=pq:primaries=%7%bt.2020";
        let entries = vf_entries(vf);
        assert_eq!(
            entries,
            [
                "@denoise:lavfi=graph=%13%hqdn3d=4,eq=1",
                "@big-flip:lavfi=graph=hflip",
                "@source-colors:format=gamma=pq:primaries=%7%bt.2020",
            ]
        );
        let labels: Vec<_> = entries.iter().map(|entry| vf_label(entry)).collect();
        assert_eq!(
            labels,
            [Some("denoise"), Some("big-flip"), Some("source-colors")]
        );
        assert_eq!(vf_label("format=gamma=pq"), None);
        assert_eq!(vf_entries(""), Vec::<&str>::new());
    }
}
