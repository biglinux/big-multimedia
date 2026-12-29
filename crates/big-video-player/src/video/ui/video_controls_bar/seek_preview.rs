use super::*;
use crate::video::ui::video_shell::cutting::pictures::Changed;
use big_media_components::time::playback_time;
use big_media_data::settings::keys;
use big_media_runtime::player::thumbnail::{
    THUMB_HEIGHT, THUMB_WIDTH, ThumbnailGenerator, ThumbnailResult,
};
use gtk::{gdk, glib};

/// The picture of a moment of the video, shown over a strip where the pointer
/// is. It never takes the pointer or the keyboard.
pub(in crate::video::ui) struct SeekPreview {
    popover: gtk::Popover,
    /// As large for every video, however its picture is shaped.
    frame: gtk::Overlay,
    thumb: gtk::Picture,
    label: gtk::Label,
    /// Runs FFmpeg on a worker thread, which ends with it.
    pictures: Rc<ThumbnailGenerator>,
    /// The very frame is shown once the pointer rests.
    is_exact: bool,
    changed: Rc<Cell<Option<Changed>>>,
}

impl SeekPreview {
    /// Over `anchor`, hidden. Its picture is the key frame before the time or,
    /// with `is_exact`, soon the very one. [`Self::detach`] it before `anchor`
    /// goes.
    pub(in crate::video::ui) fn new(anchor: &gtk::Widget, is_exact: bool) -> Self {
        let popover = gtk::Popover::builder()
            .autohide(false)
            .position(gtk::PositionType::Top)
            .css_classes(["seek-preview"])
            .build();
        popover.set_parent(anchor);
        let thumb = gtk::Picture::new();
        let frame = gtk::Overlay::builder()
            .width_request(THUMB_WIDTH)
            .height_request(THUMB_HEIGHT)
            .halign(gtk::Align::Center)
            .overflow(gtk::Overflow::Hidden)
            .css_classes(["seek-preview-thumb"])
            .build();
        frame.add_overlay(&thumb);
        thumb.update_property(&[gtk::accessible::Property::Label(&i18n("Seek preview"))]);
        let label = gtk::Label::builder()
            .css_classes(["seek-preview-time"])
            .justify(gtk::Justification::Center)
            .build();
        let content = gtk::Box::new(gtk::Orientation::Vertical, 4);
        content.append(&frame);
        content.append(&label);
        popover.set_child(Some(&content));

        let (sender, results) = async_channel::bounded::<ThumbnailResult>(1);
        let preview = Self {
            popover,
            frame,
            thumb,
            label,
            pictures: Rc::new(ThumbnailGenerator::new(sender)),
            is_exact,
            changed: Rc::default(),
        };
        preview.take(results);
        preview
    }

    /// Show the last picture asked for as it comes, the pointer still there or
    /// not.
    fn take(&self, results: async_channel::Receiver<ThumbnailResult>) {
        // Weak: this runs until the worker ends, which it would keep.
        let thumb = self.thumb.downgrade();
        let pictures = Rc::downgrade(&self.pictures);
        let changed = Rc::clone(&self.changed);
        glib::spawn_future_local(async move {
            while let Ok(result) = results.recv().await {
                let (Some(thumb), Some(pictures)) = (thumb.upgrade(), pictures.upgrade()) else {
                    break;
                };
                if !pictures.is_current(&result) {
                    continue;
                }
                let texture = result.into_texture().upcast::<gdk::Texture>();
                let picture = changed.get().and_then(|changed| changed.picture(&texture));
                thumb.set_paintable(Some(&picture.unwrap_or_else(|| texture.upcast())));
            }
        });
    }

    /// Show the second `time` of the local `file` over the column `x`, with
    /// `text` under the picture. Without a file there is the text alone.
    pub(in crate::video::ui) fn show_at(&self, x: f64, file: Option<&str>, time: f64, text: &str) {
        self.label.set_label(text);
        self.label.set_visible(!text.is_empty());
        self.frame.set_visible(file.is_some());
        if let Some(file) = file
            && self.pictures.request(file, time, self.is_exact)
        {
            self.thumb.set_paintable(gdk::Paintable::NONE);
        }
        self.popover
            .set_pointing_to(Some(&gdk::Rectangle::new(x as i32, 0, 1, 1)));
        self.popover.popup();
    }

    pub(in crate::video::ui) fn hide(&self) {
        self.popover.popdown();
    }

    /// Forget the picture asked for: another file opens.
    pub(in crate::video::ui) fn forget(&self) {
        self.pictures.invalidate();
        self.hide();
    }

    /// Show the pictures of the video as it was changed.
    pub(in crate::video::ui) fn show_changed(&self, changed: Option<Changed>) {
        if self.changed.replace(changed) != changed {
            self.pictures.invalidate();
        }
    }

    pub(in crate::video::ui) fn detach(&self) {
        if self.popover.parent().is_some() {
            self.popover.unparent();
        }
    }
}

/// Show the time, the chapter and the picture under the pointer as it moves
/// over the seek bar.
pub(super) fn wire_seek_hover(
    anchor: &gtk::Widget,
    preview: &Rc<SeekPreview>,
    duration_secs: &Rc<Cell<f64>>,
    chapters: &Rc<RefCell<Vec<(f64, String)>>>,
    current_file: &Rc<RefCell<Option<String>>>,
    settings: &Settings,
) {
    let motion = gtk::EventControllerMotion::new();
    let update = {
        // Weak: this closure is held by controllers on the anchor; a strong
        // self capture pinned the controls bar subtree after close.
        let anchor = anchor.downgrade();
        let preview = preview.clone();
        let duration_secs = duration_secs.clone();
        let chapters = chapters.clone();
        let current_file = current_file.clone();
        let settings = settings.clone();
        move |x: f64| {
            let Some(anchor) = anchor.upgrade() else {
                return;
            };
            let duration = duration_secs.get();
            let width = f64::from(anchor.width());
            if duration <= 0.0 || width <= 0.0 {
                return;
            }
            let time = (x / width).clamp(0.0, 1.0) * duration;

            let mut text = playback_time(time);
            if let Some(name) = chapter_name_at(&chapters.borrow(), time) {
                text.push('\n');
                text.push_str(name);
            }
            // No file for streams: their ffmpeg seek is too slow to keep up.
            let file = current_file.borrow();
            let file = file
                .as_deref()
                .filter(|_| settings.get_bool(keys::SEEKBAR_THUMBNAIL));
            preview.show_at(x, file, time, &text);
        }
    };
    {
        let update = update.clone();
        motion.connect_enter(move |_, x, _| update(x));
    }
    motion.connect_motion(move |_, x, _| update(x));
    {
        let preview = preview.clone();
        motion.connect_leave(move |_| preview.hide());
    }
    anchor.add_controller(motion);
}

/// Hovering Previous (`step` -1) or Next (+1) shows where it goes: that
/// video's picture and name, in the order the playlist plays (shuffled
/// too). Nothing shows where there is nowhere to go.
pub(super) fn wire_neighbor_preview(button: &gtk::Button, mpv: &MpvSlot, step: i64) {
    // One reused popover per button, for the life of the controls bar.
    let popover = gtk::Popover::builder()
        .autohide(false)
        .position(gtk::PositionType::Top)
        .css_classes(["seek-preview"])
        .build();
    popover.set_parent(button);
    big_relm4_components::feedback::popover_lifecycle::unparent_popover_on_parent_teardown(
        button.upcast_ref(),
        &popover,
    );
    let thumb = gtk::Picture::builder()
        .width_request(THUMB_WIDTH)
        .height_request(THUMB_HEIGHT)
        .content_fit(gtk::ContentFit::Contain)
        .css_classes(["seek-preview-thumb"])
        .build();
    let heading = gtk::Label::builder()
        .label(if step < 0 {
            i18n("Previous")
        } else {
            i18n("Next")
        })
        .css_classes(["caption", "dimmed"])
        .build();
    let name = gtk::Label::builder()
        .css_classes(["seek-preview-time"])
        .ellipsize(gtk::pango::EllipsizeMode::Middle)
        .max_width_chars(30)
        .build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 4);
    content.append(&thumb);
    content.append(&heading);
    content.append(&name);
    popover.set_child(Some(&content));

    // The video whose picture is up (or on its way).
    let shown: Rc<RefCell<Option<String>>> = Rc::default();
    let motion = gtk::EventControllerMotion::new();
    {
        let mpv = mpv.clone();
        let popover = popover.clone();
        // Weak: the controller lives on the button.
        let button = button.downgrade();
        motion.connect_enter(move |_, _, _| {
            let Some(button) = button.upgrade() else {
                return;
            };
            let Some(path) = mpv.borrow().as_ref().and_then(|mpv| {
                let index = usize::try_from(mpv.get_playlist_pos() + step).ok()?;
                mpv.get_playlist_entry(index)
            }) else {
                // Nowhere to go: the tooltip names the button instead.
                button.set_has_tooltip(true);
                return;
            };
            // The preview says "Next" and where: a tooltip over it would too.
            button.set_has_tooltip(false);
            name.set_label(&big_media_runtime::media::playlist::display_name(&path));
            if shown.borrow().as_deref() != Some(path.as_str()) {
                shown.replace(Some(path.clone()));
                thumb.set_paintable(gdk::Paintable::NONE);
                let local = !crate::video::ui::video_shell::is_remote_uri(&path);
                thumb.set_visible(local);
                if local {
                    let thumb = thumb.downgrade();
                    let shown = shown.clone();
                    glib::spawn_future_local(async move {
                        let texture =
                            big_media_runtime::media::thumbnail::load_texture(path.clone()).await;
                        let (Some(texture), Some(thumb)) = (texture, thumb.upgrade()) else {
                            return;
                        };
                        // Still the one hovered: the pointer may have moved on.
                        if shown.borrow().as_deref() == Some(path.as_str()) {
                            thumb.set_paintable(Some(&texture));
                        }
                    });
                }
            }
            popover.popup();
        });
    }
    // Clicked, it goes there, so the preview matches where the click leads.
    button.connect_clicked({
        let popover = popover.downgrade();
        move |_| {
            if let Some(popover) = popover.upgrade() {
                popover.popdown();
            }
        }
    });
    motion.connect_leave(move |_| popover.popdown());
    button.add_controller(motion);
}

/// Title of the last chapter at or before `time` (non-empty), else `None`.
fn chapter_name_at(chapters: &[(f64, String)], time: f64) -> Option<&str> {
    let mut current: Option<&str> = None;
    for (start, title) in chapters {
        if *start <= time {
            current = Some(title.as_str());
        } else {
            break;
        }
    }
    current.filter(|title| !title.is_empty())
}
