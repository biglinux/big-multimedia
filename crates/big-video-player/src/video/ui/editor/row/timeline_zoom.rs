//! The row seen from nearer: the photos and videos along their time, and how
//! near that is.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use big_gtk_kit::tooltip::icon_button;
use big_media_components::text::{precise_time, times_text};
use big_media_data::i18n::i18n;
use big_media_widgets::time::playback_time;
use big_media_widgets::time::view::{place_of_zoom, zoom_at};

use super::timeline::{ClipSpan, LaidSpan, Timeline, VideoSpan};
use crate::video::ui::editor::over_picture::overlay_selection::all_laid;
use crate::video::ui::editor::{Editor, Input};
use crate::video::ui::video_shell::cutting::clock::keep_left_to_right;
use crate::video::ui::video_shell::cutting::pictures::Changed;

/// Under so many seconds in sight, whole seconds do not tell its ends apart
/// from what is a little beside them.
const FINE_UNDER: f64 = 10.0;

pub struct Near {
    pub root: gtk::Box,
    pub timeline: Timeline,
}

impl Near {
    pub fn new(input: &relm4::Sender<Input>) -> Self {
        let end = || {
            gtk::Label::builder()
                .css_classes(["caption", "dimmed", "numeric"])
                .build()
        };
        let (first, last) = (end(), end());
        let slider = big_gtk_kit::slider::with_range(gtk::Orientation::Horizontal, 0.0, 100.0, 1.0);
        slider.set_draw_value(false);
        slider.set_width_request(176);
        slider.update_property(&[gtk::accessible::Property::Label(&i18n("Zoom"))]);
        let farther = icon_button("zoom-out-symbolic", &i18n("Zoom Out"), &["flat"]);
        let nearer = icon_button("zoom-in-symbolic", &i18n("Zoom In"), &["flat"]);
        // Set while the slider shows how near it is, which is no choice.
        let is_showing = Rc::new(Cell::new(false));
        let timeline = Timeline::new(input, {
            let (first, last) = (first.downgrade(), last.downgrade());
            let (slider, is_showing) = (slider.downgrade(), Rc::clone(&is_showing));
            let (farther, nearer) = (farther.downgrade(), nearer.downgrade());
            move |view, most| {
                let told = |second| {
                    if view.shown() < FINE_UNDER {
                        precise_time(second)
                    } else {
                        playback_time(second)
                    }
                };
                for (label, second) in [(&first, view.start()), (&last, view.end())] {
                    if let Some(label) = label.upgrade() {
                        label.set_label(&told(second));
                    }
                }
                if let Some(slider) = slider.upgrade() {
                    is_showing.set(true);
                    slider.set_value(place_of_zoom(view.zoom(), most));
                    is_showing.set(false);
                    let told = times_text(view.zoom());
                    slider.update_property(&[gtk::accessible::Property::ValueText(&told)]);
                }
                for (button, can) in [(&farther, view.zoom() > 1.0), (&nearer, view.zoom() < most)]
                {
                    if let Some(button) = button.upgrade() {
                        button.set_sensitive(can);
                    }
                }
            }
        });
        slider.connect_value_changed({
            let timeline = timeline.downgrade();
            move |slider| {
                if let Some(timeline) = timeline.upgrade().filter(|_| !is_showing.get()) {
                    timeline.zoom_to(zoom_at(slider.value(), timeline.most_zoom()));
                }
            }
        });
        for (button, is_nearer) in [(&farther, false), (&nearer, true)] {
            let timeline = timeline.downgrade();
            button.connect_clicked(move |_| {
                if let Some(timeline) = timeline.upgrade() {
                    timeline.zoom_by_step(is_nearer);
                }
            });
        }
        let middle = gtk::Box::builder().spacing(4).build();
        middle.append(&farther);
        middle.append(&slider);
        middle.append(&nearer);
        let foot = gtk::CenterBox::builder()
            .start_widget(&first)
            .center_widget(&middle)
            .end_widget(&last)
            .build();
        keep_left_to_right(&foot);
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .css_classes(["near-row"])
            .visible(false)
            .build();
        root.append(&timeline);
        root.append(&foot);
        Self { root, timeline }
    }
}

impl Editor {
    /// Show the row along its time, where that is what is under the picture.
    pub fn show_timeline(&mut self) {
        if !self.shows_cards() || !self.bottom.is_near() {
            return;
        }
        let marks = &self.marking.marks;
        let (mut clips, mut laid) = (Vec::new(), Vec::new());
        for place in 0..self.film.len() {
            let clip = self.film.clip(place);
            let edits = self.film.edits(place, marks);
            let video = self.film.left_of(place, marks).zip(clip.source.as_ref());
            let video = video.map(|(left, source)| VideoSpan {
                path: clip.path.clone(),
                file: big_media_engines::url::path_text(&clip.path).into_owned(),
                left,
                changed: Changed::by(&edits, source.size()),
                sound: source.first_sound(&edits.left_out),
            });
            let over = all_laid(&edits).into_iter();
            laid.extend(over.map(|(what, name, shown)| LaidSpan {
                clip: clip.id,
                laid: what,
                name,
                time: self.told_in(place, shown),
            }));
            clips.push(ClipSpan {
                id: clip.id,
                name: self.film.short_name(place),
                seconds: self.film.seconds(place, marks),
                still: self.files.picture(clip, &edits),
                video,
            });
        }
        let timeline = &self.bottom.near.timeline;
        timeline.show(clips, self.film.open().id, laid, self.chosen);
        timeline.set_position(self.second(), self.is_playing);
    }
}
