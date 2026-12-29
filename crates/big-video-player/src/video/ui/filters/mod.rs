//! The settings panel's Effects page: one column of groups by what a person
//! wants: improve the picture, enlarge a small video, color, artistic effects.
//! Color temperature is the Picture page's, which takes its `vf` helpers from
//! here.
//!
//! Its controls change the filter chain of the running mpv; only the
//! enlargement is saved.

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

use big_media_data::settings::Settings;
use big_media_runtime::player::mpv_backend::MpvBackend;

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

/// The page, scrolled by the panel.
pub(crate) fn effects_page(mpv: &Arc<MpvBackend>, settings: &Settings) -> gtk::Box {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 18);
    let [improve, color, artistic] = convertible_groups(mpv);
    page.append(&improve);
    page.append(&groups_shader::build_upscaler_group(mpv, settings));
    page.append(&color);
    page.append(&artistic);
    page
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
