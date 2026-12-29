//! The sound of the whole video as a graph: its upper half marks parts, its
//! lower half moves the position, and the picture under the pointer shows over
//! it.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use big_converter_ui::LevelReader;
use big_converter_ui::waveform::{Asked, Levels, Waveform};
use big_gtk_kit::tooltip::icon_button;
use big_media_app::files::file_name;
use big_media_widgets::time::view::MOST_ZOOM;
use gtk::glib;
use gtk::prelude::*;

use super::CutAction;
use super::marks::Marks;
use super::parts::{PartsMode, as_cut};
use super::pictures::Changed;
use super::sound::SoundSource;
use crate::video::ui::video_controls_bar::seek_preview::SeekPreview;
use big_media_data::i18n::i18n;

/// The graph's share of the window's height, and its bounds in pixels.
const HEIGHT_SHARE: f64 = 0.16;
const LEAST_HEIGHT: i32 = 72;
const MOST_HEIGHT: i32 = 160;
/// How much closer a press on a zoom button shows.
const ZOOM_STEP: f64 = 2.0;

pub(in crate::video::ui) struct Graph {
    pub(super) root: gtk::Overlay,
    /// Farther and nearer.
    pub(super) zoom: [gtk::Button; 2],
    pub(super) waveform: Waveform,
    preview: Rc<SeekPreview>,
    file: Rc<RefCell<Option<String>>>,
    reader: RefCell<LevelReader>,
    sound: Rc<RefCell<Option<SoundSource>>>,
    is_playing: Cell<bool>,
}

impl Graph {
    pub(super) fn new(act: &Rc<dyn Fn(CutAction)>) -> Self {
        let farther = icon_button("zoom-out-symbolic", &i18n("Zoom Out"), &["circular"]);
        let nearer = icon_button("zoom-in-symbolic", &i18n("Zoom In"), &["circular"]);
        let act = Rc::clone(act);
        let (waveform, root) = Waveform::new({
            let (farther, nearer) = (farther.downgrade(), nearer.downgrade());
            move |asked| match asked {
                Asked::Seek(time) => act(CutAction::Point(time)),
                Asked::Drag(time) => act(CutAction::Seek(time)),
                Asked::Start(Some(time)) => act(CutAction::BeginAt(time)),
                Asked::Start(None) => act(CutAction::GiveUp),
                Asked::Mark(cuts) => act(CutAction::Place(cuts)),
                Asked::Remove(index) => act(CutAction::UnmarkAt(index)),
                Asked::Zoomed(zoom) => {
                    for (button, can) in [(&farther, zoom > 1.0), (&nearer, zoom < MOST_ZOOM)] {
                        if let Some(button) = button.upgrade() {
                            button.set_sensitive(can);
                        }
                    }
                }
            }
        });
        root.set_size_request(-1, LEAST_HEIGHT);
        for (button, is_nearer) in [(&farther, false), (&nearer, true)] {
            button.set_valign(gtk::Align::Center);
            let waveform = waveform.downgrade();
            button.connect_clicked(move |_| {
                if let Some(waveform) = waveform.upgrade() {
                    waveform.zoom_by(if is_nearer {
                        ZOOM_STEP
                    } else {
                        1.0 / ZOOM_STEP
                    });
                }
            });
        }

        let preview = Rc::new(SeekPreview::new(root.upcast_ref(), true));
        let file: Rc<RefCell<Option<String>>> = Rc::default();
        waveform.connect_pointer({
            let (preview, file) = (Rc::clone(&preview), Rc::clone(&file));
            move |pointer| match (pointer, &*file.borrow()) {
                // The graph itself tells the time.
                (Some(at), Some(file)) => preview.show_at(at.x, Some(file), at.second, ""),
                _ => preview.hide(),
            }
        });
        Self {
            root,
            zoom: [farther, nearer],
            waveform,
            preview,
            file,
            reader: RefCell::default(),
            sound: Rc::default(),
            is_playing: Cell::default(),
        }
    }

    /// Show the video at `path`, its sound still to come.
    pub(super) fn open(&self, path: &Path) {
        self.close();
        let file = big_media_engines::url::path_text(path).into_owned();
        self.file.replace(Some(file));
    }

    /// What the video's file is called.
    pub(super) fn file_name(&self) -> String {
        let file = self.file.borrow();
        file.as_ref()
            .map_or_default(|file| file_name(Path::new(file)))
    }

    /// Stop reading, and forget the video.
    pub(super) fn close(&self) {
        self.preview.forget();
        self.file.take();
        self.sound.take();
        self.reader.borrow_mut().stop();
        self.waveform.open(0.0, &[]);
        self.waveform.set_levels(Levels::Silent);
    }

    /// Draw this sound, read as it shows; none for a video without one.
    pub(super) fn set_sound(&self, sound: Option<SoundSource>) {
        if *self.sound.borrow() == sound {
            return;
        }
        self.sound.replace(sound.clone());
        let Some(asked) = sound else {
            self.reader.borrow_mut().stop();
            self.waveform.set_levels(Levels::Silent);
            return;
        };
        self.waveform.set_levels(Levels::Reading);
        let (sender, readings) = async_channel::unbounded();
        let path = asked.path.clone();
        self.reader
            .borrow_mut()
            .read_nth(path, asked.track, move |reading| {
                // Closed once the graph is gone.
                let _ = sender.try_send(reading);
            });
        let waveform = self.waveform.downgrade();
        let sound = Rc::downgrade(&self.sound);
        glib::spawn_future_local(async move {
            while let Ok(reading) = readings.recv().await {
                let (Some(waveform), Some(sound)) = (waveform.upgrade(), sound.upgrade()) else {
                    break;
                };
                if sound.borrow().as_ref() != Some(&asked) {
                    break;
                }
                waveform.set_levels(match reading {
                    Ok(peaks) => Levels::Read(peaks),
                    Err(error) => {
                        log::warn!("the graph of the sound could not be read: {error:?}");
                        Levels::Failed
                    }
                });
            }
        });
    }

    pub(super) fn show(&self, marks: &Marks) {
        let parts = marks.parts();
        let cuts: Vec<_> = parts.list().iter().map(as_cut).collect();
        let chosen = parts.selected().map(|chosen| chosen.id);
        let waveform = &self.waveform;
        waveform.set_seconds(parts.duration());
        waveform.set_cuts(&cuts);
        waveform.set_chosen(parts.list().iter().position(|part| Some(part.id) == chosen));
        waveform.set_started(parts.pending());
        waveform.set_removes(marks.mode() == PartsMode::Remove);
    }

    pub(super) fn set_position(&self, position: f64) {
        self.waveform.set_position(position, self.is_playing.get());
    }

    pub(super) fn set_playing(&self, is_playing: bool) {
        self.is_playing.set(is_playing);
    }

    /// Show the pictures of the video as it was changed.
    pub(super) fn show_changed(&self, changed: Option<Changed>) {
        self.preview.show_changed(changed);
    }

    /// Take a share of a window `height` pixels tall.
    pub(in crate::video::ui) fn fit(&self, height: i32) {
        let share = (f64::from(height) * HEIGHT_SHARE) as i32;
        self.root
            .set_size_request(-1, share.clamp(LEAST_HEIGHT, MOST_HEIGHT));
    }
}

impl Drop for Graph {
    fn drop(&mut self) {
        self.preview.detach();
    }
}
