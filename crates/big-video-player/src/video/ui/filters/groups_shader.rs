//! GPU picture controls for the filters dialog: the sharpening and gradient
//! smoothing mpv renders, and the one shader set that enlarges a video smaller
//! than its window (FSR, RAVU or Anime4K), with whether it acts at the size
//! the picture has now.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use adw::prelude::*;
use big_media_convert::PictureEffect;
use big_player_ui::preference_rows::add_combo_row;
use big_relm4_components::layout::preferences::BigPreferencesGroupSpec;

use super::filter_specs::SHARPNESS;
use super::vf_row::{filter_expander, level_row, wire_filter_expander};
use crate::config;
use crate::i18n::i18n;
use crate::player::mpv_backend::MpvBackend;
use crate::player::mpv_backend::shader_gen::{self, ShaderParam};
use crate::settings::{Settings, keys};

/// mpv's `sharpen` at 100% strength.
const SHARPEN_AT_FULL: f64 = 4.4;

/// Sharpness: mpv's GPU unsharp mask, after scaling, so it works at any size
/// and with any enlargement.
pub(super) fn build_sharpness_row(mpv: &Arc<MpvBackend>) -> adw::ExpanderRow {
    let current = mpv.sharpen();
    let is_active = current > 0.001;
    let expander = filter_expander(
        &i18n("Sharpness"),
        &i18n("Crisper edges and fine detail"),
        is_active,
    );

    let percent = if is_active {
        current / SHARPEN_AT_FULL * 100.0
    } else {
        SHARPNESS.default
    };
    let row = level_row(
        i18n("Strength"),
        Some(i18n("Too much draws bright outlines around edges")),
        &SHARPNESS,
        percent,
        |value| format!("{value:.0}"),
    );
    expander.add_row(&row.root);

    let apply = {
        let mpv = Arc::clone(mpv);
        let adjustment = row.adjustment.downgrade();
        move || {
            if let Some(adjustment) = adjustment.upgrade() {
                mpv.set_sharpen(sharpen_at(adjustment.value()));
            }
        }
    };
    let mpv = Arc::clone(mpv);
    let changed = wire_filter_expander(&expander, Duration::from_millis(100), apply, move || {
        mpv.set_sharpen(0.0);
    });
    row.adjustment.connect_value_changed(move |_| changed());

    expander
}

/// mpv's `sharpen` at `percent` of the strength.
pub(crate) fn sharpen_at(percent: f64) -> f64 {
    percent / 100.0 * SHARPEN_AT_FULL
}

/// Smooth gradients and sharpness.
pub(crate) type ShaderEffects = (Option<PictureEffect>, Option<PictureEffect>);

/// The page's GPU effects the person turned on, as a new video takes them:
/// smooth gradients first, as mpv debands the source, and sharpness last, as
/// mpv sharpens after scaling. The deband `profile`, the saved picture quality,
/// brings is no change to the video: sent, it would make the converter remake
/// one it could copy.
pub(crate) fn shader_effects(mpv: &MpvBackend, profile: &str) -> ShaderEffects {
    let chosen = mpv.deband() && !MpvBackend::profile_debands(profile);
    let sharpen = mpv.sharpen();
    let sharpness = (sharpen > 0.001).then(|| {
        let percent = (sharpen / SHARPEN_AT_FULL * 100.0).round();
        PictureEffect::Sharpness(percent.clamp(10.0, 100.0))
    });
    (chosen.then_some(PictureEffect::SmoothGradients), sharpness)
}

/// Smooth gradients: mpv's GPU deband.
pub(super) fn build_deband_row(mpv: &Arc<MpvBackend>) -> adw::SwitchRow {
    let row = adw::SwitchRow::builder()
        .title(i18n("Smooth Gradients"))
        .subtitle(i18n("Removes the steps in skies and dark scenes"))
        .active(mpv.deband())
        .build();
    super::vf_row::align_with_expanders(&row);
    let mpv = Arc::clone(mpv);
    row.connect_active_notify(move |row| mpv.set_deband(row.is_active()));
    row
}

/// How a video smaller than its window is enlarged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Upscaler {
    Off,
    /// AMD FidelityFX Super Resolution: edge-aware, light on the GPU.
    Fsr,
    /// RAVU-Lite r4: rebuilds lines and edges when doubling, heavier.
    Ravu,
    /// Anime4K preset A: for cartoons and anime only.
    Anime,
}

impl Upscaler {
    /// In the order the dropdown lists them.
    const ALL: [Self; 4] = [Self::Off, Self::Fsr, Self::Ravu, Self::Anime];

    /// The value saved under [`keys::BUILTIN_UPSCALER`].
    fn id(self) -> &'static str {
        match self {
            Self::Off => "",
            Self::Fsr => "fsr",
            Self::Ravu => "ravu",
            Self::Anime => "anime",
        }
    }

    /// The upscaler saved as `id`, off when unknown or not installed.
    fn from_id(id: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|upscaler| upscaler.id() == id && upscaler.installed())
            .unwrap_or(Self::Off)
    }

    fn saved(settings: &Settings) -> Self {
        Self::from_id(&settings.get_string(keys::BUILTIN_UPSCALER))
    }

    fn label(self) -> String {
        match self {
            Self::Off => i18n("Off"),
            Self::Fsr => i18n("Fast"),
            Self::Ravu => i18n("Detailed"),
            Self::Anime => i18n("Cartoon and Anime"),
        }
    }

    fn installed(self) -> bool {
        match self {
            Self::Off => true,
            Self::Fsr => Path::new(config::SHADERS_DIR).is_dir(),
            Self::Ravu => shader_gen::neural_shaders_available(),
            Self::Anime => shader_gen::anime4k_dir().is_dir(),
        }
    }

    /// Whether its shaders run at an enlargement of `x` by `y`: the `WHEN`
    /// line each one carries.
    fn acts_at(self, x: f64, y: f64) -> bool {
        match self {
            Self::Off => false,
            Self::Fsr => x * y > 1.0,
            Self::Ravu => x > std::f64::consts::SQRT_2 && y > std::f64::consts::SQRT_2,
            Self::Anime => x > 1.2 && y > 1.2,
        }
    }

    /// The least enlargement per side it acts at, for telling the person.
    fn least_enlargement(self) -> f64 {
        match self {
            Self::Off | Self::Fsr => 1.0,
            Self::Ravu => std::f64::consts::SQRT_2,
            Self::Anime => 1.2,
        }
    }

    /// The shaders it puts on the picture, in order.
    fn shaders(self) -> Vec<String> {
        match self {
            Self::Off => Vec::new(),
            // At full sharpening, the strength asked for these upscalers.
            Self::Fsr => vec![shader_gen::shader_path(
                "FSR.glsl",
                &[ShaderParam {
                    define_name: "SHARPNESS",
                    value: 0.0,
                    precision: 2,
                }],
            )],
            Self::Ravu => shader_gen::neural_upscaler_path("ravu-r4")
                .into_iter()
                .collect(),
            Self::Anime => {
                let dir = shader_gen::anime4k_dir();
                shader_gen::anime4k_preset_shaders("a")
                    .iter()
                    .filter_map(|name| dir.join(name).to_str().map(str::to_owned))
                    .collect()
            }
        }
    }
}

/// Take every enlargement shader off the picture and put `upscaler`'s on.
fn apply_upscaler(mpv: &MpvBackend, upscaler: Upscaler) {
    let anime4k = shader_gen::anime4k_dir();
    let ravu = shader_gen::ravu_dir();
    // Only these files of the system directory: a prefix of the whole
    // directory would also take a person's own shaders kept beside them.
    let template = Path::new(config::SHADERS_DIR).join("FSR.glsl");
    let generated = shader_gen::user_shaders_dir();
    let prefixes = [
        Some(anime4k.as_path()),
        Some(ravu.as_path()),
        Some(template.as_path()),
        generated.as_deref(),
    ];
    for prefix in prefixes.into_iter().flatten().filter_map(Path::to_str) {
        mpv.glsl_shader_remove_prefix(prefix);
    }
    for shader in upscaler.shaders() {
        mpv.glsl_shader_append(&shader);
    }
}

/// Whether an enlargement acts on the picture as it is drawn now.
#[derive(Debug, PartialEq)]
enum UpscalerState {
    /// Off, or no picture drawn yet to say it for.
    Unknown,
    NotInstalled,
    /// Acting, at this enlargement per side.
    Acting(f64),
    NotSmaller,
    /// Too little enlarged: it needs at least this much per side.
    TooLittle(f64),
}

/// What `upscaler` does to a picture whose source and drawn sizes, width and
/// height in pixels, are `sizes`.
fn upscaler_state(
    upscaler: Upscaler,
    installed: bool,
    sizes: Option<((f64, f64), (f64, f64))>,
) -> UpscalerState {
    if upscaler == Upscaler::Off {
        return UpscalerState::Unknown;
    }
    if !installed {
        return UpscalerState::NotInstalled;
    }
    let Some(((source_w, source_h), (shown_w, shown_h))) = sizes else {
        return UpscalerState::Unknown;
    };
    let (x, y) = (shown_w / source_w, shown_h / source_h);
    if upscaler.acts_at(x, y) {
        UpscalerState::Acting(x.min(y))
    } else if x.min(y) <= 1.0 {
        UpscalerState::NotSmaller
    } else {
        UpscalerState::TooLittle(upscaler.least_enlargement())
    }
}

/// What the enlargement row says about the picture as it is drawn now.
fn upscaler_status(mpv: &MpvBackend, upscaler: Upscaler) -> String {
    let source = mpv.get_video_dimensions();
    let sizes = source
        .zip(mpv.video_display_size())
        .map(|((width, height), shown)| ((width as f64, height as f64), shown));
    match upscaler_state(upscaler, upscaler.installed(), sizes) {
        UpscalerState::Unknown => i18n("Acts when the video is smaller than the window"),
        UpscalerState::NotInstalled => i18n("Not available: its files are not installed"),
        UpscalerState::Acting(factor) => i18n("Acting now: {height}p enlarged {factor}×")
            .replace(
                "{height}",
                &source.map_or(0, |(_, height)| height).to_string(),
            )
            .replace(
                "{factor}",
                &big_media_components::text::decimal_text(factor, 1),
            ),
        UpscalerState::NotSmaller => {
            i18n("No effect now: the video is not smaller than the window")
        }
        UpscalerState::TooLittle(least) => {
            i18n("No effect now: it needs the video enlarged {least}× or more").replace(
                "{least}",
                &big_media_components::text::decimal_text(least, 1),
            )
        }
    }
}

/// Enlarging a video smaller than its window: one choice, and whether it acts
/// at the size the picture has now.
pub(super) fn build_upscaler_group(
    mpv: &Arc<MpvBackend>,
    settings: &Settings,
) -> adw::PreferencesGroup {
    const IDS: &[&str] = &["", "fsr", "ravu", "anime"];
    let group = BigPreferencesGroupSpec::new(i18n("Small Video")).build();
    let labels = Upscaler::ALL.map(Upscaler::label);
    let row = add_combo_row(
        &group,
        &i18n("Enlarge With"),
        &upscaler_status(mpv, Upscaler::saved(settings)),
        &labels.each_ref().map(String::as_str),
        IDS,
        keys::BUILTIN_UPSCALER,
        settings,
        {
            let mpv = Arc::clone(mpv);
            move |id| apply_upscaler(&mpv, Upscaler::from_id(id))
        },
    );
    let chosen = |row: &adw::ComboRow| {
        Upscaler::ALL
            .get(row.selected() as usize)
            .copied()
            .unwrap_or(Upscaler::Off)
    };
    {
        let mpv = Arc::clone(mpv);
        row.connect_selected_notify(move |row| {
            row.set_subtitle(&upscaler_status(&mpv, chosen(row)));
        });
    }
    // The picture's size changes with the window, so the status is read again
    // each time the row shows.
    let mpv = Arc::clone(mpv);
    row.connect_map(move |row| row.set_subtitle(&upscaler_status(&mpv, chosen(row))));
    group
}

/// The enlargement the dialog saved, empty when off or not installed.
pub(crate) fn saved_enhancement(settings: &Settings) -> String {
    Upscaler::saved(settings).id().to_owned()
}

/// Save `id` as the enlargement, as [`saved_enhancement`] returns it.
pub(crate) fn put_enhancement(settings: &Settings, id: &str) {
    let _ = settings.put_string(keys::BUILTIN_UPSCALER, id);
}

/// Put the saved enlargement on the picture: it outlives the session, so the
/// shaders must too (the dialog shows it as on).
pub(crate) fn apply_saved_enhancement(mpv: &MpvBackend, settings: &Settings) {
    apply_upscaler(mpv, Upscaler::saved(settings));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_video_leaves_out_the_profile_deband() {
        let (sender, _events) = async_channel::unbounded();
        let mpv = MpvBackend::new_audio_only_with_output(sender, "").unwrap();
        mpv.set_deband(true);
        assert!(shader_effects(&mpv, "high-quality").0.is_none());
        assert_eq!(
            shader_effects(&mpv, "balanced").0,
            Some(PictureEffect::SmoothGradients)
        );
    }

    /// Factors from each shader's `WHEN` line: FSR acts above 1× in area,
    /// RAVU above √2 per side, Anime4K above 1.2 per side.
    #[test]
    fn enlargement_acts_by_video_size() {
        let shown = (1920.0, 1080.0);
        let at = |upscaler, source| upscaler_state(upscaler, true, Some((source, shown)));
        assert_eq!(
            at(Upscaler::Fsr, (1280.0, 720.0)),
            UpscalerState::Acting(1.5)
        );
        assert_eq!(
            at(Upscaler::Ravu, (1280.0, 720.0)),
            UpscalerState::Acting(1.5)
        );
        assert_eq!(
            at(Upscaler::Ravu, (1600.0, 900.0)),
            UpscalerState::TooLittle(std::f64::consts::SQRT_2)
        );
        assert_eq!(
            at(Upscaler::Anime, (1600.0, 900.0)),
            UpscalerState::TooLittle(1.2)
        );
        assert_eq!(
            at(Upscaler::Anime, (1440.0, 810.0)),
            UpscalerState::Acting(1920.0 / 1440.0)
        );
        assert_eq!(
            at(Upscaler::Fsr, (1920.0, 1080.0)),
            UpscalerState::NotSmaller
        );
        assert_eq!(
            at(Upscaler::Fsr, (3840.0, 2160.0)),
            UpscalerState::NotSmaller
        );
        assert_eq!(at(Upscaler::Off, (640.0, 360.0)), UpscalerState::Unknown);
        assert_eq!(
            upscaler_state(Upscaler::Fsr, true, None),
            UpscalerState::Unknown
        );
        assert_eq!(
            upscaler_state(Upscaler::Ravu, false, Some(((640.0, 360.0), shown))),
            UpscalerState::NotInstalled
        );
    }

    #[test]
    fn unknown_enlargement_reads_as_off() {
        let settings = Settings::memory_only();
        put_enhancement(&settings, "cas");
        assert_eq!(Upscaler::saved(&settings), Upscaler::Off);
    }
}
