//! The settings panel's Effects page, as a Relm4 component.
//!
//! One column of groups, scrolled by the panel, by what a person wants: improve the
//! picture, enlarge a small video, color, artistic effects; color temperature
//! is the Picture page's, which takes its `vf` helpers from here. Controls
//! drive the shell's live `Arc<MpvBackend>` directly; the enlargement
//! persists through `Settings`. Filter-string math is the testable
//! `filter_specs` module.
//!
//! Self-contained: the page owns no playback state and emits no intents; it
//! mutates the mpv filter chain in place. The panel launches it `.detach()`ed.

mod filter_specs;
mod groups_shader;
mod groups_vf;
mod vf_row;

pub(crate) use filter_specs::{colortemp_vf, temperature_kelvin, temperature_position};
pub(crate) use groups_shader::{
    ShaderEffects, apply_saved_enhancement, put_enhancement, saved_enhancement, shader_effects,
    sharpen_at,
};
pub(crate) use groups_vf::{effect_entry, picture_effect};
pub(super) use vf_row::{align_with_expanders, filter_expander};

use std::sync::Arc;

use adw::prelude::*;
use relm4::{Component, ComponentParts, ComponentSender};

use crate::player::mpv_backend::MpvBackend;
use crate::settings::Settings;

/// Init payload: the shell's live mpv backend + the player settings store.
pub struct VideoFiltersDialogInit {
    /// Live mpv backend (the filters mutate its `vf` chain + render props).
    pub mpv: Arc<MpvBackend>,
    /// Player settings (shader/upscaler choices persist here).
    pub settings: Settings,
}

/// The effects a new video can have too, read from what `mpv` shows and changing
/// it: what improves the picture, its color and the artistic ones.
pub(crate) fn convertible_groups(mpv: &Arc<MpvBackend>) -> [adw::PreferencesGroup; 3] {
    let current_vf = mpv.get_vf();
    [
        groups_vf::build_improve_group(mpv, &current_vf),
        groups_vf::build_color_group(mpv, &current_vf),
        groups_vf::build_effects_group(mpv, &current_vf),
    ]
}

/// The filters dialog has no inbound messages: every control wires itself to
/// mpv on construction.
#[derive(Debug)]
pub enum VideoFiltersDialogInput {}

/// Relm4 video filters/shaders dialog.
pub struct VideoFiltersDialog;

impl Component for VideoFiltersDialog {
    type Init = VideoFiltersDialogInit;
    type Input = VideoFiltersDialogInput;
    type Output = ();
    type CommandOutput = ();
    type Root = gtk::Box;
    type Widgets = ();

    fn init_root() -> Self::Root {
        gtk::Box::new(gtk::Orientation::Vertical, 18)
    }

    fn init(
        init: Self::Init,
        page: Self::Root,
        _sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let mpv = init.mpv;
        let settings = init.settings;
        let [improve, color, artistic] = convertible_groups(&mpv);
        page.append(&improve);
        page.append(&groups_shader::build_upscaler_group(&mpv, &settings));
        page.append(&color);
        page.append(&artistic);

        ComponentParts {
            model: Self,
            widgets: (),
        }
    }

    fn update(
        &mut self,
        _message: Self::Input,
        _sender: ComponentSender<Self>,
        _root: &Self::Root,
    ) {
    }
}

#[cfg(test)]
mod lifetime_tests {
    use super::*;

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn filter_controls_release_the_backend() {
        use std::cell::Cell;
        use std::rc::Rc;

        struct Finalized(Rc<Cell<usize>>);
        impl Drop for Finalized {
            fn drop(&mut self) {
                self.0.set(self.0.get() + 1);
            }
        }
        gtk::init().unwrap();
        adw::init().unwrap();
        let (sender, _receiver) = async_channel::unbounded();
        let mpv = Arc::new(MpvBackend::new_audio_only_with_output(sender, "").unwrap());
        let finalized = Rc::new(Cell::new(0));
        let mut created = 0;
        for _ in 0..25 {
            let adjustments = groups_vf::build_improve_group(&mpv, "");
            let colors = groups_vf::build_color_group(&mpv, "");
            let effects = groups_vf::build_effects_group(&mpv, "");
            let mut widgets = vec![
                effects.clone().upcast::<gtk::Widget>(),
                colors.clone().upcast(),
                adjustments.clone().upcast(),
            ];
            while let Some(widget) = widgets.pop() {
                let object = if let Some(scale) = widget.downcast_ref::<gtk::Scale>() {
                    Some(scale.adjustment().upcast::<gtk::glib::Object>())
                } else {
                    widget
                        .downcast_ref::<adw::ComboRow>()
                        .map(|combo| combo.clone().upcast())
                };
                if let Some(object) = object {
                    // SAFETY: the test owns this key and never accesses its stored data.
                    unsafe {
                        object.set_qdata(
                            gtk::glib::Quark::from_str("filter-finalization"),
                            Finalized(finalized.clone()),
                        );
                    }
                    created += 1;
                }
                widgets.extend(big_gtk_kit::widget_tree::children(&widget));
            }
            drop(adjustments);
            drop(colors);
            drop(effects);
            assert_eq!(Arc::strong_count(&mpv), 1, "filter handlers retained mpv");
        }
        assert_eq!(created, 150, "five sliders and one combo per cycle");
        assert_eq!(finalized.get(), created, "filter control finalizations");
    }
}
