//! The editor's part before and between videos: the edits kept, going on with
//! one of them and beginning another.

use std::path::{Path, PathBuf};

use adw::prelude::*;
use big_media_data::i18n::{i18n, ni18n};
use big_relm4_components::feedback::confirm::confirm_destructive;
use big_video_converter::{Begun, StartRequest};
use gtk::{gio, glib};

use super::start_page::missing;
use crate::video::ui::editor::tools::music;
use crate::video::ui::editor::{Editor, Input};

impl Editor {
    pub fn leave_or_begin(&mut self, message: Input) {
        match message {
            Input::Start(request) => self.offer(*request),
            Input::GoOn(id) => self.go_on(id),
            Input::Begin(id) => {
                if let Some(starting) = &self.starting {
                    (starting.begin)(Begun::Kept(id));
                }
            }
            Input::Forget(id) => self.ask_to_forget(id),
            Input::Forgotten(id) => {
                if let Some(starting) = &mut self.starting {
                    (starting.forget)(id);
                    starting.kept.retain(|kept| kept.id != id);
                    self.start_page.remove(id);
                }
            }
            Input::GoHome => {
                let input = self.input.clone();
                glib::timeout_add_local_once(self.rows_wait(), move || {
                    let _ = input.send(Input::Home);
                });
            }
            _ => self.go_home(),
        }
    }

    /// Offer the edits kept, once the list has all of the video that is open.
    fn offer(&mut self, mut request: StartRequest) {
        self.closing.cancel();
        self.to_begin.append(&mut request.files);
        if self.request.is_some() {
            self.go_home();
            return;
        }
        let input = self.input.clone();
        request
            .over
            .connect_cancelled_local(move |_| _ = input.send(Input::Over));
        self.show_start(true);
        self.start_page.back.set_visible(request.is_from_list);
        if self.adding.is_none() {
            self.start_page.show(&request.kept);
        }
        self.starting = Some(request);
        let files = std::mem::take(&mut self.to_begin);
        self.add(files, false);
    }

    /// Leave the video. The list asks for the edits kept to be offered.
    fn go_home(&mut self) {
        self.finish_changes();
        if let Some(request) = self.request.take() {
            self.films_over();
            if let Some(mpv) = self.mpv() {
                mpv.stop();
            }
            (request.home)();
        }
    }

    pub fn show_start(&self, is_starting: bool) {
        self.start_page.root.set_visible(is_starting);
        self.widgets.column.set_visible(!is_starting);
    }

    /// Go on with the kept edit `id`, or tell which files it lacks.
    fn go_on(&self, id: u64) {
        let kept = self.starting.iter().flat_map(|starting| &starting.kept);
        let Some(kept) = kept.into_iter().find(|kept| kept.id == id) else {
            return;
        };
        let files: Vec<PathBuf> = kept.files().map(Path::to_owned).collect();
        let (input, root) = (self.input.clone(), self.root.downgrade());
        glib::spawn_future_local(async move {
            // They may be on a drive that takes its time.
            let missing = gio::spawn_blocking(move || missing(&files)).await;
            let missing = missing.unwrap_or_default();
            if missing.is_empty() {
                let _ = input.send(Input::Begin(id));
                return;
            }
            let Some(root) = root.upgrade() else {
                return;
            };
            let count = missing.len() as u64;
            let told = ni18n(
                "Connect the drive or card it is on, or put it back where it was. If it was deleted, this edit has no more use.",
                "Connect the drive or card they are on, or put them back where they were. If they were deleted, this edit has no more use.",
                count,
            );
            confirm_destructive(
                Some(&root),
                &ni18n("A File Is Missing", "Some Files Are Missing", count),
                &format!("{}\n\n{told}", missing.join("\n")),
                &i18n("Delete the Edit"),
                &i18n("Close"),
                move |is_sure| {
                    if is_sure {
                        let _ = input.send(Input::Forgotten(id));
                    }
                },
            );
        });
    }

    fn ask_to_forget(&self, id: u64) {
        let input = self.input.clone();
        confirm_destructive(
            Some(&self.root),
            &i18n("Delete This Edit?"),
            &i18n("Your photos and videos stay where they are."),
            &i18n("Delete"),
            &i18n("Cancel"),
            move |is_sure| {
                if is_sure {
                    let _ = input.send(Input::Forgotten(id));
                }
            },
        );
    }

    /// Begin a video with the files named by `ids`, which were read, and `song`
    /// for its music. The list gives it back to be changed.
    pub fn begin_video(&mut self, ids: &[u64], song: Option<PathBuf>) {
        let Some(starting) = &self.starting else {
            return;
        };
        let marks = &mut self.marking.marks;
        self.film.add(ids, marks);
        if let Some(song) = song.filter(|_| !ids.is_empty()) {
            self.film.set_music(Some(music::usual(song)), marks);
        }
        let begun = if ids.is_empty() {
            None
        } else {
            self.film.edited(&self.marking.marks)
        };
        match begun {
            Some(video) => (starting.begin)(Begun::New(Box::new(video))),
            None => self.start_page.show(&starting.kept),
        }
        self.films_over();
    }
}
