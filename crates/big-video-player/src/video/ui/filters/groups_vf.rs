//! The groups of the effects page that run as software filters: reducing
//! grain, color styles and artistic effects. Their controls drive
//! `mpv.vf_append`/`mpv.vf_remove` on an `Arc<MpvBackend>` directly; filter
//! string math lives in [`super::filter_specs`].

use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use big_media_convert::PictureEffect;
use big_relm4_components::layout::preferences::BigPreferencesGroupSpec;

use super::filter_specs::{
    BLOCK_SIZE, BLUR, GRAIN_STRENGTH, TRAIL, active_vf_graph, hqdn3d_vf, vf_graph_number,
    vf_graph_param,
};
use super::vf_row::{VfFilterSpec, build_vf_expander_row};
use big_media_components::text::decimal_text;
use big_media_data::i18n::i18n;
use big_media_runtime::player::mpv_backend::MpvBackend;

/// The `vf` label of the color style.
const COLOR_STYLE_LABEL: &str = "curves_preset";
/// FFmpeg's `curves` presets, in the order the color style lists them after "None".
const COLOR_STYLES: [(&str, PictureEffect); 3] = [
    ("vintage", PictureEffect::Vintage),
    ("cross_process", PictureEffect::CrossProcess),
    ("color_negative", PictureEffect::Negative),
];
const MONOCHROME_LABEL: &str = "monochrome";
const VIGNETTE_LABEL: &str = "vignette";
const MOSAIC_LABEL: &str = "pixelize";
const BLUR_LABEL: &str = "gblur";
const TRAIL_LABEL: &str = "lagfun";
const GRAIN_LABEL: &str = "hqdn3d";

/// The effect of one entry of mpv's `vf` that a new video can have; `None` for
/// an entry this page does not make.
pub(crate) fn picture_effect(entry: &str) -> Option<PictureEffect> {
    let label = entry.strip_prefix('@')?.split(':').next()?;
    let graph = active_vf_graph(entry, label)?;
    let level = |key| vf_graph_number(&graph, key);
    Some(match label {
        MONOCHROME_LABEL => PictureEffect::Monochrome,
        VIGNETTE_LABEL => PictureEffect::Vignette,
        COLOR_STYLE_LABEL => {
            let preset = vf_graph_param(&graph, "preset")?;
            let is_it = |(name, _): &(&str, PictureEffect)| *name == preset;
            COLOR_STYLES.into_iter().find(is_it)?.1
        }
        MOSAIC_LABEL => PictureEffect::Mosaic(level("width")? as u32),
        BLUR_LABEL => PictureEffect::Blur(level("sigma")?),
        TRAIL_LABEL => PictureEffect::MotionTrail(level("decay")?),
        GRAIN_LABEL => PictureEffect::ReduceGrain(level("luma_spatial")?),
        _ => return None,
    })
}

/// The `vf` label and the graph that show `effect`, which [`picture_effect`]
/// reads back; `None` for one mpv shows without a filter.
pub(super) fn filter_of(effect: PictureEffect) -> Option<(&'static str, String)> {
    Some(match effect {
        PictureEffect::Monochrome => (MONOCHROME_LABEL, "monochrome".into()),
        PictureEffect::Vignette => (VIGNETTE_LABEL, "vignette".into()),
        PictureEffect::Vintage | PictureEffect::CrossProcess | PictureEffect::Negative => {
            let (preset, _) = COLOR_STYLES.into_iter().find(|(_, it)| *it == effect)?;
            (COLOR_STYLE_LABEL, format!("curves=preset={preset}"))
        }
        PictureEffect::Mosaic(side) => {
            (MOSAIC_LABEL, format!("pixelize=width={side}:height={side}"))
        }
        PictureEffect::Blur(sigma) => (BLUR_LABEL, format!("gblur=sigma={sigma:.1}")),
        PictureEffect::MotionTrail(decay) => (TRAIL_LABEL, format!("lagfun=decay={decay:.2}")),
        PictureEffect::ReduceGrain(strength) => (GRAIN_LABEL, hqdn3d_vf(strength)),
        PictureEffect::SmoothGradients | PictureEffect::Sharpness(_) => return None,
    })
}

/// `effect` as an entry of mpv's `vf`.
pub(crate) fn effect_entry(effect: PictureEffect) -> Option<String> {
    filter_of(effect).map(|(label, graph)| format!("@{label}:lavfi=[{graph}]"))
}

/// A dimmed line under a group's rows.
fn note_label(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .wrap(true)
        .margin_top(6)
        .margin_start(12)
        .margin_end(12)
        .css_classes(["caption", "dimmed"])
        .build()
}

/// Improve the picture: grain, sharpness and gradients, each named for what
/// it fixes.
pub(super) fn build_improve_group(
    mpv: &Arc<MpvBackend>,
    current_vf: &str,
) -> adw::PreferencesGroup {
    let group = BigPreferencesGroupSpec::new(i18n("Improve the Picture")).build();
    group.add(&build_vf_expander_row(
        mpv,
        current_vf,
        VfFilterSpec {
            param: "luma_spatial",
            title: i18n("Reduce Grain"),
            subtitle: i18n("For old videos or ones filmed in low light"),
            slider_title: i18n("Strength"),
            slider_subtitle: Some(i18n("Uses more processing power while on")),
            slider: GRAIN_STRENGTH,
            value_text: |value| decimal_text(value, 1),
            effect: PictureEffect::ReduceGrain,
        },
    ));
    group.add(&super::groups_shader::build_sharpness_row(mpv));
    group.add(&super::groups_shader::build_deband_row(mpv));
    group
}

/// A switch that shows `effect` while on.
fn add_vf_switch_row(
    group: &adw::PreferencesGroup,
    mpv: &Arc<MpvBackend>,
    current_vf: &str,
    effect: PictureEffect,
    title: &str,
    subtitle: &str,
) -> adw::SwitchRow {
    let row = adw::SwitchRow::builder()
        .title(title)
        .subtitle(subtitle)
        .build();
    super::vf_row::align_with_expanders(&row);
    if let Some((label, graph)) = filter_of(effect) {
        row.set_active(active_vf_graph(current_vf, label).is_some());
        let mpv = Arc::clone(mpv);
        row.connect_active_notify(move |row| {
            if row.is_active() {
                mpv.vf_append(label, &graph);
            } else {
                mpv.vf_remove(label);
            }
        });
    }
    group.add(&row);
    row
}

/// A line under `group` saying what its filters cost, shown while mpv runs
/// one of `labels`. The returned callback reads mpv's chain again.
fn add_cost_note(
    group: &adw::PreferencesGroup,
    mpv: &Arc<MpvBackend>,
    labels: &'static [&'static str],
) -> Rc<dyn Fn()> {
    let note = note_label(&i18n("These effects use more processing power while on"));
    group.add(&note);
    let note = note.downgrade();
    let mpv = Arc::clone(mpv);
    let refresh: Rc<dyn Fn()> = Rc::new(move || {
        if let Some(note) = note.upgrade() {
            let vf = mpv.get_vf();
            note.set_visible(
                labels
                    .iter()
                    .any(|label| active_vf_graph(&vf, label).is_some()),
            );
        }
    });
    refresh();
    refresh
}

/// Color: a style for the whole picture, and black and white.
pub(super) fn build_color_group(mpv: &Arc<MpvBackend>, current_vf: &str) -> adw::PreferencesGroup {
    let group = BigPreferencesGroupSpec::new(i18n("Color")).build();
    let selected = active_vf_graph(current_vf, COLOR_STYLE_LABEL)
        .and_then(|graph| vf_graph_param(&graph, "preset"))
        .and_then(|id| COLOR_STYLES.iter().position(|(known, _)| *known == id))
        .map_or(0, |index| index + 1);
    let labels = [
        i18n("None"),
        i18n("Vintage"),
        i18n("Cross Process"),
        i18n("Color Negative"),
    ];
    let style = big_relm4_components::input::dropdown::build(
        adw::ComboRow::builder()
            .title(i18n("Color Style"))
            .model(&gtk::StringList::new(
                &labels.each_ref().map(String::as_str),
            ))
            .selected(u32::try_from(selected).unwrap_or(0)),
    );
    group.add(&style);
    style.connect_selected_notify({
        let mpv = Arc::clone(mpv);
        move |style| {
            let preset = (style.selected() as usize)
                .checked_sub(1)
                .and_then(|index| COLOR_STYLES.get(index));
            match preset.and_then(|(_, effect)| filter_of(*effect)) {
                Some((label, graph)) => mpv.vf_append(label, &graph),
                None => mpv.vf_remove(COLOR_STYLE_LABEL),
            }
        }
    });
    let monochrome = add_vf_switch_row(
        &group,
        mpv,
        current_vf,
        PictureEffect::Monochrome,
        &i18n("Black and White"),
        "",
    );
    let refresh = add_cost_note(&group, mpv, &[COLOR_STYLE_LABEL, MONOCHROME_LABEL]);
    style.connect_selected_notify({
        let refresh = Rc::clone(&refresh);
        move |_| refresh()
    });
    monochrome.connect_active_notify(move |_| refresh());
    group
}

/// Artistic effects: changes of look, not of quality.
pub(super) fn build_effects_group(
    mpv: &Arc<MpvBackend>,
    current_vf: &str,
) -> adw::PreferencesGroup {
    let group = BigPreferencesGroupSpec::new(i18n("Artistic Effects")).build();
    let vignette = add_vf_switch_row(
        &group,
        mpv,
        current_vf,
        PictureEffect::Vignette,
        &i18n("Vignette"),
        &i18n("Darkens the edges"),
    );
    let expanders = [
        VfFilterSpec {
            param: "width",
            title: i18n("Mosaic"),
            subtitle: i18n("The picture in blocks"),
            slider_title: i18n("Block Size"),
            slider: BLOCK_SIZE,
            value_text: |value| format!("{:.0}", value.trunc()),
            effect: |side| PictureEffect::Mosaic(side as u32),
            slider_subtitle: None,
        },
        VfFilterSpec {
            param: "sigma",
            title: i18n("Blur"),
            subtitle: i18n("A soft picture, out of focus"),
            slider_title: i18n("Strength"),
            slider: BLUR,
            value_text: |value| decimal_text(value, 1),
            effect: PictureEffect::Blur,
            slider_subtitle: None,
        },
        VfFilterSpec {
            param: "decay",
            title: i18n("Motion Trail"),
            subtitle: i18n("A trail that fades little by little"),
            slider_title: i18n("Length"),
            slider: TRAIL,
            value_text: |value| decimal_text(value, 2),
            effect: PictureEffect::MotionTrail,
            slider_subtitle: None,
        },
    ]
    .map(|spec| {
        let row = build_vf_expander_row(mpv, current_vf, spec);
        group.add(&row);
        row
    });
    let refresh = add_cost_note(
        &group,
        mpv,
        &[VIGNETTE_LABEL, MOSAIC_LABEL, BLUR_LABEL, TRAIL_LABEL],
    );
    for expander in &expanders {
        let refresh = Rc::clone(&refresh);
        expander.connect_enable_expansion_notify(move |_| refresh());
    }
    vignette.connect_active_notify(move |_| refresh());
    group
}
