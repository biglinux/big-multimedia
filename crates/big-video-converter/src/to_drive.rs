//! Copies the new video to a pen drive and tells when it may be pulled out.

use std::cell::OnceCell;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use adw::prelude::*;
use big_converter_ui::KeepAwake;
use big_media_components::player_chrome::percent_text;
use big_media_convert::{Cancel, ConvertedVideo, Error, copy_files};
use big_media_data::i18n::i18n;
use big_relm4_components::feedback::announce::announce_from_window;
use gtk::{gio, glib};

use crate::estimates::lacking;
use crate::queue_view::{Line, Mark};
use crate::window::{Input, SaveAct, too_little_room};

/// A drive that can be taken out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drive {
    pub name: String,
    pub folder: PathBuf,
}

impl Drive {
    /// Those mounted now. What an account mounts is under `/run/media`; a fixed
    /// disk of this computer can be there too.
    fn all(monitor: &gio::VolumeMonitor) -> Vec<Self> {
        let mounts = monitor.mounts().into_iter();
        let mounts = mounts.filter(|mount| {
            !mount.is_shadowed() && mount.drive().is_none_or(|drive| drive.is_removable())
        });
        let drives = mounts.filter_map(|mount| {
            let folder = mount.root().path()?;
            folder.starts_with("/run/media").then(|| Self {
                name: mount.name().into(),
                folder,
            })
        });
        drives.collect()
    }
}

/// A copy to a drive, on its way or over.
pub struct Copying {
    drive: Drive,
    state: State,
}

enum State {
    Running {
        fraction: f64,
        cancel: Arc<Cancel>,
        _awake: Option<KeepAwake>,
    },
    Done,
    /// The copy is on a drive that was taken out since.
    TakenOut,
    Failed(Error),
}

impl Copying {
    pub fn new(drive: Drive, cancel: Arc<Cancel>, awake: Option<KeepAwake>) -> Self {
        let state = State::Running {
            fraction: 0.0,
            cancel,
            _awake: awake,
        };
        Self { drive, state }
    }

    pub fn is_running(&self) -> bool {
        matches!(self.state, State::Running { .. })
    }

    pub fn got_to(&mut self, now: f64) {
        if let State::Running { fraction, .. } = &mut self.state {
            *fraction = now;
        }
    }

    pub fn stop(&self) {
        if let State::Running { cancel, .. } = &self.state {
            cancel.cancel();
        }
    }

    pub fn end(&mut self, result: Result<(), Error>) {
        self.state = result.map_or_else(State::Failed, |()| State::Done);
    }

    /// What is mounted now. A drive that comes later is another one, even with
    /// the name and the folder of the one that took the copy.
    pub fn drives_are(&mut self, drives: &[Drive]) {
        if matches!(self.state, State::Done) && !drives.contains(&self.drive) {
            self.state = State::TakenOut;
        }
    }

    /// Why there is no copy, unless the person stopped it.
    pub fn failure(&self) -> Option<&Error> {
        match &self.state {
            State::Failed(error) if *error != Error::Cancelled => Some(error),
            _ => None,
        }
    }

    fn about(&self, text: &str) -> String {
        text.replace("{drive}", &self.drive.name)
    }

    pub fn is_done(&self) -> bool {
        matches!(self.state, State::Done | State::TakenOut)
    }

    /// That it is done, in words.
    pub fn done(&self) -> String {
        self.about(&i18n("Copied to {drive}"))
    }
}

/// Copy `video` into `folder`. Blocks.
pub fn copy(
    video: &ConvertedVideo,
    folder: &Path,
    cancel: &Cancel,
    report: &dyn Fn(f64),
) -> Result<(), Error> {
    if let Some(lacking) = lacking(vec![(folder.to_owned(), video.sizes.iter().sum())]) {
        return Err(Error::Failed {
            message: too_little_room(&lacking),
            details: String::new(),
            lacks_room: true,
        });
    }
    copy_files(&video.outputs, folder, cancel, report).map(drop)
}

/// A button for each drive, and how the copy to one goes.
pub struct ToDrive {
    /// Has room for how it goes as soon as there is a drive.
    pub widget: gtk::Stack,
    /// Where the buttons are, after others.
    row: adw::WrapBox,
    buttons: Vec<(Drive, gtk::Button)>,
    running: gtk::Box,
    over: gtk::Box,
    told: gtk::Label,
    progress: gtk::ProgressBar,
    percent: gtk::Label,
    stop: gtk::Button,
    result: Line,
    /// It tells of nothing once nobody holds it.
    monitor: OnceCell<gio::VolumeMonitor>,
    input: relm4::Sender<Input>,
}

impl ToDrive {
    pub fn new(row: &adw::WrapBox, input: &relm4::Sender<Input>) -> Self {
        let told = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .css_classes(["heading"])
            .build();
        let progress = gtk::ProgressBar::builder()
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        let percent = gtk::Label::builder()
            .width_chars(4)
            .xalign(1.0)
            .css_classes(["numeric"])
            .build();
        let stop = gtk::Button::with_label(&i18n("Cancel"));
        stop.connect_clicked({
            let input = input.clone();
            move |_| _ = input.send(Input::Save(SaveAct::StopCopy))
        });
        let bar = gtk::Box::builder().spacing(12).build();
        bar.append(&progress);
        bar.append(&percent);
        bar.append(&stop);
        let running = gtk::Box::new(gtk::Orientation::Vertical, 4);
        running.append(&told);
        running.append(&bar);
        let result = Line::new();
        // A stack shows no hidden child, which the line is without a text.
        let over = gtk::Box::new(gtk::Orientation::Vertical, 0);
        over.append(&result.widget);
        let widget = gtk::Stack::builder().visible(false).build();
        widget.add_child(&over);
        widget.add_child(&running);
        Self {
            widget,
            row: row.clone(),
            buttons: Vec::new(),
            running,
            over,
            told,
            progress,
            percent,
            stop,
            result,
            monitor: OnceCell::new(),
            input: input.clone(),
        }
    }

    /// Follow what drives come and go, through `input`, while this is shown.
    pub fn watch(&self) {
        let monitor = self.monitor.get_or_init(|| self.followed_monitor());
        let drives = Drive::all(monitor);
        let _ = self.input.send(Input::Save(SaveAct::Drives(drives)));
    }

    fn followed_monitor(&self) -> gio::VolumeMonitor {
        let monitor = gio::VolumeMonitor::get();
        let widget = &self.widget;
        for signal in ["mount-added", "mount-removed"] {
            let input = self.input.clone();
            monitor.connect_closure(
                signal,
                false,
                glib::closure_local!(
                    #[watch]
                    widget,
                    move |monitor: gio::VolumeMonitor, _: gio::Mount| {
                        if widget.root().is_some() {
                            let drives = Drive::all(&monitor);
                            let _ = input.send(Input::Save(SaveAct::Drives(drives)));
                        }
                    }
                ),
            );
        }
        monitor
    }

    /// Offer `drives`, with what there is of a copy to one.
    pub fn offer(&mut self, drives: Vec<Drive>, copying: Option<&Copying>) {
        for (_, button) in self.buttons.drain(..) {
            self.row.remove(&button);
        }
        for drive in drives {
            let text = i18n("Copy to {drive}").replace("{drive}", &drive.name);
            let button = gtk::Button::builder().label(text).can_shrink(true).build();
            button.connect_clicked({
                let (drive, input) = (drive.clone(), self.input.clone());
                move |_| _ = input.send(Input::Save(SaveAct::Copy(drive.clone())))
            });
            self.row.append(&button);
            self.buttons.push((drive, button));
        }
        self.show(copying);
    }

    pub fn show(&self, copying: Option<&Copying>) {
        let was_running = self.widget.visible_child().as_ref() == Some(self.running.upcast_ref());
        let had_focus = self.stop.is_focus();
        let is_running = copying.is_some_and(Copying::is_running);
        self.widget
            .set_visible(copying.is_some() || !self.buttons.is_empty());
        if is_running {
            self.widget.set_visible_child(&self.running);
        } else {
            self.widget.set_visible_child(&self.over);
        }
        for (drive, button) in &self.buttons {
            let has_it =
                copying.is_some_and(|it| matches!(it.state, State::Done) && it.drive == *drive);
            button.set_sensitive(!is_running && !has_it);
        }
        let Some(copying) = copying else {
            self.result.show("", None);
            return;
        };
        if let State::Running {
            fraction, cancel, ..
        } = &copying.state
        {
            let is_stopping = cancel.is_cancelled();
            self.told.set_label(&if is_stopping {
                i18n("Cancelling…")
            } else {
                copying.about(&i18n("Copying to {drive}…"))
            });
            self.stop.set_sensitive(!is_stopping);
            self.progress.set_fraction(*fraction);
            let percent = (fraction * 100.0).floor();
            self.percent.set_label(&percent_text(percent));
            self.result.show("", None);
            if !was_running {
                self.stop.grab_focus();
                self.announce(&self.told.label());
            }
            return;
        }
        let (text, mark) = match &copying.state {
            State::Done => {
                let text = i18n("Copied to {drive}. Eject it before you pull it out.");
                (copying.about(&text), Mark::Good)
            }
            State::TakenOut => (copying.done(), Mark::Good),
            State::Running { .. } | State::Failed(_) => {
                let failure = copying.failure().map(Error::to_string);
                (failure.unwrap_or_default(), Mark::Bad)
            }
        };
        if was_running {
            self.announce(&text);
        }
        if had_focus {
            self.row.child_focus(gtk::DirectionType::TabForward);
        }
        self.result.show(&text, Some(mark));
    }

    fn announce(&self, text: &str) {
        announce_from_window(
            &self.widget,
            text,
            gtk::AccessibleAnnouncementPriority::Medium,
        );
    }
}
