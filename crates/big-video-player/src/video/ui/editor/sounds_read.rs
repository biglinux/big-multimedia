//! How loud the videos of the row are, read one after the other.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use big_media_convert::{AudioTrack, Cancel, Error, Peaks, peaks};
use gtk::glib;

/// What is known of the sound of each file: up to 256 KiB, or nothing where it
/// cannot be read.
#[derive(Default)]
pub(super) struct SoundsRead {
    known: RefCell<HashMap<PathBuf, Option<Peaks>>>,
    is_reading: Cell<bool>,
    cancel: Arc<Cancel>,
}

impl Drop for SoundsRead {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl SoundsRead {
    /// Read the first of `wanted` that is not known, unless another one is being
    /// read. `arrived` hears of what was read of it so far, and at last whether
    /// all of it is there.
    pub(super) fn ask<'a>(
        self: &Rc<Self>,
        mut wanted: impl Iterator<Item = (&'a Path, &'a AudioTrack)>,
        arrived: impl Fn(bool) + 'static,
    ) {
        if self.is_reading.get() {
            return;
        }
        let known = self.known.borrow();
        let Some((path, track)) = wanted.find(|(path, _)| !known.contains_key(*path)) else {
            return;
        };
        drop(known);
        self.is_reading.set(true);
        let (path, track) = (path.to_owned(), track.clone());
        let (sender, read) = async_channel::unbounded::<(Result<Peaks, Error>, bool)>();
        std::thread::spawn({
            let (path, cancel) = (path.clone(), Arc::clone(&self.cancel));
            move || {
                let so_far = |peaks| _ = sender.send_blocking((Ok(peaks), false));
                let all = peaks(&path, &track, &cancel, so_far);
                let _ = sender.send_blocking((all, true));
            }
        });
        let sounds = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok((read, is_all)) = read.recv().await {
                let Some(sounds) = sounds.upgrade() else {
                    return;
                };
                let read = read
                    .inspect_err(|problem| log::warn!("no sound of {}: {problem}", path.display()));
                sounds.known.borrow_mut().insert(path.clone(), read.ok());
                if is_all {
                    sounds.is_reading.set(false);
                }
                arrived(is_all);
            }
        });
    }

    /// Give `draw` what is known of the sound of the file at `path`.
    pub(super) fn with(&self, path: &Path, draw: impl FnOnce(&Peaks)) {
        if let Some(Some(peaks)) = self.known.borrow().get(path) {
            draw(peaks);
        }
    }
}
