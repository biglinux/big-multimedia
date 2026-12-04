//! The groups of the effects page that run as software filters: reducing
//! grain, color styles and artistic effects. Their controls drive
//! `mpv.vf_append`/`mpv.vf_remove` on an `Arc<MpvBackend>` directly; filter
//! string math lives in [`super::filter_specs`].

use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use big_relm4_components::layout::preferences::BigPreferencesGroupSpec;

use super::filter_specs::{
    BLOCK_SIZE, BLUR, GRAIN_STRENGTH, Level, TRAIL, active_vf_graph, hqdn3d_vf, pixelize_vf,
    vf_graph_number, vf_graph_param,
};
use super::vf_row::{VfFilterSpec, build_vf_expander_row};
use crate::i18n::{i18n, pi18n};
use crate::player::mpv_backend::MpvBackend;
use big_media_runtime::converter_handoff::JobEffect;

/// The `vf` label of the color style.
const COLOR_STYLE_LABEL: &str = "curves_preset";
/// ffmpeg `curves` presets, in the order the color style lists them after "None".
const COLOR_STYLES: [&str; 3] = ["vintage", "cross_process", "color_negative"];
const MONOCHROME_LABEL: &str = "monochrome";
const VIGNETTE_LABEL: &str = "vignette";
const MOSAIC_LABEL: &str = "pixelize";
const BLUR_LABEL: &str = "gblur";
const TRAIL_LABEL: &str = "lagfun";
const GRAIN_LABEL: &str = "hqdn3d";

/// The effect of one entry of mpv's `vf` as Big Video Converter names it in a
/// job, with its level; `None` for an entry this page does not make.
pub(crate) fn job_effect(entry: &str) -> Option<JobEffect> {
    let label = entry.strip_prefix('@')?.split(':').next()?;
    let graph = active_vf_graph(entry, label)?;
    let level = |key| vf_graph_number(&graph, key);
    let effect = |id, level| Some(JobEffect { id, level });
    match label {
        MONOCHROME_LABEL => effect("monochrome", None),
        VIGNETTE_LABEL => effect("vignette", None),
        COLOR_STYLE_LABEL => {
            let preset = vf_graph_param(&graph, "preset")?;
            let id = COLOR_STYLES.into_iter().find(|known| *known == preset)?;
            effect(id, None)
        }
        MOSAIC_LABEL => effect("mosaic", Some(level("width")?)),
        BLUR_LABEL => effect("blur", Some(level("sigma")?)),
        TRAIL_LABEL => effect("motion_trail", Some(level("decay")?)),
        GRAIN_LABEL => effect("reduce_grain", Some(level("luma_spatial")?)),
        _ => None,
    }
}

/// The word for a strength.
pub(super) fn strength_text(level: Level) -> String {
    match level {
        Level::Low => pi18n("strength", "Light"),
        Level::Medium => pi18n("strength", "Medium"),
        Level::High => pi18n("strength", "Strong"),
    }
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
            label: GRAIN_LABEL,
            param: "luma_spatial",
            title: i18n("Reduce Grain"),
            subtitle: i18n("For old videos or ones filmed in low light"),
            slider_title: i18n("Strength"),
            slider_subtitle: Some(i18n("Uses more processing power while on")),
            slider: GRAIN_STRENGTH,
            words: |value| strength_text(GRAIN_STRENGTH.level(value)),
            format_vf: hqdn3d_vf,
        },
    ));
    group.add(&super::groups_shader::build_sharpness_row(mpv));
    group.add(&super::groups_shader::build_deband_row(mpv));
    group
}

/// A switch that puts `filter` in the chain under `label` while on.
fn add_vf_switch_row(
    group: &adw::PreferencesGroup,
    mpv: &Arc<MpvBackend>,
    current_vf: &str,
    (label, filter): (&'static str, &'static str),
    title: &str,
    subtitle: &str,
) -> adw::SwitchRow {
    let row = adw::SwitchRow::builder()
        .title(title)
        .subtitle(subtitle)
        .active(active_vf_graph(current_vf, label).is_some())
        .build();
    super::vf_row::align_with_expanders(&row);
    let mpv = Arc::clone(mpv);
    row.connect_active_notify(move |row| {
        if row.is_active() {
            mpv.vf_append(label, filter);
        } else {
            mpv.vf_remove(label);
        }
    });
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
        .and_then(|id| COLOR_STYLES.iter().position(|known| *known == id))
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
            match preset {
                Some(id) => mpv.vf_append(COLOR_STYLE_LABEL, &format!("curves=preset={id}")),
                None => mpv.vf_remove(COLOR_STYLE_LABEL),
            }
        }
    });
    let monochrome = add_vf_switch_row(
        &group,
        mpv,
        current_vf,
        (MONOCHROME_LABEL, "monochrome"),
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
        (VIGNETTE_LABEL, "vignette"),
        &i18n("Vignette"),
        &i18n("Darkens the edges"),
    );
    let expanders = [
        VfFilterSpec {
            label: MOSAIC_LABEL,
            param: "width",
            title: i18n("Mosaic"),
            subtitle: i18n("The picture in blocks"),
            slider_title: i18n("Block Size"),
            slider: BLOCK_SIZE,
            words: |value| match BLOCK_SIZE.level(value) {
                Level::Low => pi18n("size", "Small"),
                Level::Medium => pi18n("size", "Medium"),
                Level::High => pi18n("size", "Large"),
            },
            format_vf: pixelize_vf,
            slider_subtitle: None,
        },
        VfFilterSpec {
            label: BLUR_LABEL,
            param: "sigma",
            title: i18n("Blur"),
            subtitle: i18n("A soft picture, out of focus"),
            slider_title: i18n("Strength"),
            slider: BLUR,
            words: |value| strength_text(BLUR.level(value)),
            format_vf: |sigma| format!("gblur=sigma={sigma:.1}"),
            slider_subtitle: None,
        },
        VfFilterSpec {
            label: TRAIL_LABEL,
            param: "decay",
            title: i18n("Motion Trail"),
            subtitle: i18n("A trail that fades little by little"),
            slider_title: i18n("Length"),
            slider: TRAIL,
            words: |value| match TRAIL.level(value) {
                Level::Low => pi18n("length", "Short"),
                Level::Medium => pi18n("length", "Medium"),
                Level::High => pi18n("length", "Long"),
            },
            format_vf: |decay| format!("lagfun=decay={decay:.2}"),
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
