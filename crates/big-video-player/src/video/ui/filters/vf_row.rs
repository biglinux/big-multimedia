//! Shared widget helper of the effects page: `build_vf_expander_row`, an
//! ExpanderRow holding one level row that owns the enable/disable and
//! debounced-apply lifecycle of an effect with one level that mpv shows with a
//! `vf` filter, driving an `Arc<MpvBackend>` handle.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use adw::prelude::*;
use big_media_convert::PictureEffect;
use big_media_runtime::player::mpv_backend::MpvBackend;
use big_media_widgets::input::debounce::Resting;

use super::filter_specs::{LevelSlider, active_vf_graph, vf_graph_number};
use super::groups_vf::filter_of;
use crate::video::ui::media_adjust::level_row::{LevelRow, LevelSpec};

/// How long a slider rests before its filter is rebuilt in mpv's chain.
const APPLY_DEBOUNCE: Duration = Duration::from_millis(300);

/// Spec for a single-parameter `vf` filter row.
pub(super) struct VfFilterSpec {
    /// The graph option holding the slider's value, read back from mpv so an
    /// active filter shows the value it runs with.
    pub(super) param: &'static str,
    pub(super) title: String,
    pub(super) subtitle: String,
    pub(super) slider_title: String,
    /// A line under the slider's title, such as what the filter costs.
    pub(super) slider_subtitle: Option<String>,
    pub(super) slider: LevelSlider,
    /// The slider's value as shown.
    pub(super) value_text: fn(f64) -> String,
    /// The effect at the slider's value, which mpv shows with a filter.
    pub(super) effect: fn(f64) -> PictureEffect,
}

/// An expander turned on and off by its switch. libadwaita names the switch
/// after the expander, which without a name of its own reads out every row
/// inside it once open.
pub(in crate::video::ui) fn filter_expander(
    title: &str,
    subtitle: &str,
    enabled: bool,
) -> adw::ExpanderRow {
    let expander = adw::ExpanderRow::builder()
        .title(title)
        .subtitle(subtitle)
        .show_enable_switch(true)
        .enable_expansion(enabled)
        .build();
    expander.update_property(&[
        gtk::accessible::Property::Label(title),
        gtk::accessible::Property::Description(subtitle),
    ]);
    expander
}

/// Room after a switch row's switch for the arrow an expander row draws
/// there, so the switches of a list mixing both stand in one column.
pub(in crate::video::ui) fn align_with_expanders(row: &adw::SwitchRow) {
    row.add_suffix(
        &gtk::Box::builder()
            .width_request(EXPANDER_ARROW_ROOM)
            .build(),
    );
}

/// The width of an expander row's arrow beyond the switch, in pixels.
const EXPANDER_ARROW_ROOM: i32 = 19;

/// The level row of `slider` at `value`, for the inside of an expander.
pub(super) fn level_row(
    title: String,
    subtitle: Option<String>,
    slider: &LevelSlider,
    value: f64,
    value_text: fn(f64) -> String,
) -> LevelRow {
    LevelRow::new(LevelSpec {
        title,
        subtitle,
        range: (slider.min, slider.max, slider.step),
        normal: slider.default,
        initial: value,
        value_text,
    })
}

/// Build an ExpanderRow whose enable-switch appends/removes the vf filter and
/// whose slider re-applies (debounced) while enabled.
pub(super) fn build_vf_expander_row(
    mpv: &Arc<MpvBackend>,
    current_vf: &str,
    spec: VfFilterSpec,
) -> adw::ExpanderRow {
    let active = filter_of((spec.effect)(spec.slider.default))
        .and_then(|(label, _)| active_vf_graph(current_vf, label));
    let expander = filter_expander(&spec.title, &spec.subtitle, active.is_some());

    let value = active
        .and_then(|graph| vf_graph_number(&graph, spec.param))
        .unwrap_or(spec.slider.default);
    let row = level_row(
        spec.slider_title,
        spec.slider_subtitle,
        &spec.slider,
        value,
        spec.value_text,
    );
    expander.add_row(&row.root);

    let effect = spec.effect;
    let apply = {
        let mpv = Arc::clone(mpv);
        let adjustment = row.adjustment.downgrade();
        move || {
            let level = adjustment.upgrade().map(|adjustment| adjustment.value());
            if let Some((label, graph)) = level.and_then(|level| filter_of(effect(level))) {
                mpv.vf_append(label, &graph);
            }
        }
    };

    let mpv = Arc::clone(mpv);
    let normal = spec.slider.default;
    let changed = wire_filter_expander(&expander, APPLY_DEBOUNCE, apply, move || {
        if let Some((label, _)) = filter_of(effect(normal)) {
            mpv.vf_remove(label);
        }
    });
    row.adjustment.connect_value_changed(move |_| changed());

    expander
}

/// Run `apply` when `expander` is switched on and `remove` when it is switched
/// off. The returned callback reapplies `debounce` after a value change, and
/// only while the expander is on.
pub(super) fn wire_filter_expander(
    expander: &adw::ExpanderRow,
    debounce: Duration,
    apply: impl Fn() + Clone + 'static,
    remove: impl Fn() + 'static,
) -> Rc<dyn Fn()> {
    let apply_on_toggle = apply.clone();
    expander.connect_enable_expansion_notify(move |row| {
        if row.enables_expansion() {
            apply_on_toggle();
        } else {
            remove();
        }
    });
    let resting = Resting::default();
    // Weak: the expander owns the value widgets whose handlers keep this
    // callback, so a strong capture would be a cycle that leaks on close.
    let expander = expander.downgrade();
    Rc::new(move || {
        if !expander
            .upgrade()
            .is_some_and(|row| row.enables_expansion())
        {
            return;
        }
        let (apply, expander) = (apply.clone(), expander.clone());
        // Switched off before the delay ends: nothing to reapply.
        resting.arm(debounce, move || {
            if expander
                .upgrade()
                .is_some_and(|row| row.enables_expansion())
            {
                apply();
            }
        });
    })
}
