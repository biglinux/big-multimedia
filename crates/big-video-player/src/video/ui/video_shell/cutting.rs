//! The cutting screen: mark parts of the video while watching it, say whether
//! they stay or leave, and save what is left as a new video. The marks live in
//! [`marks`], the widgets that take the controls' place in [`tray`], and
//! [`shell`] is the shell side: entering, leaving, playing and saving.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicI64, Ordering};

use big_media_convert::{Cut, VideoCut};
use gtk::prelude::*;

pub(in crate::video::ui) mod clock;
mod graph;
mod header;
pub(in crate::video::ui) mod marking;
pub(in crate::video::ui) mod marks;
pub(super) mod parts;
pub(in crate::video::ui) mod pictures;
mod save_dialog;
mod saving;
mod shell;
pub(in crate::video::ui) mod sound;
pub(in crate::video::ui) mod time_entry;
pub(in crate::video::ui) mod tray;

use marking::Marking;
use marks::{Marks, Outcome};
use parts::PartsMode;
use save_dialog::{SaveDialog, SaveRequest};
use saving::{Change, Saving};

/// What the person does on the cutting screen, sent to the shell.
#[derive(Clone, Debug)]
pub enum CutAction {
    /// The controls bar's Cut button or its window action.
    Toggle,
    /// Back to playing; the marks stay for this video.
    Leave,
    /// Escape: one step out of what is being done, and at last out of here.
    Escape,
    /// Go on in the editor, with these marks.
    OpenEditor,

    /// Go there, and choose the part under it.
    Point(f64),
    Seek(f64),
    /// This many seconds ahead, or back.
    SeekBy(f64),
    /// Choose the marked part after this place, or before, and go there.
    Neighbor {
        forward: bool,
    },
    TogglePlay,
    Frame {
        forward: bool,
    },
    /// Playback should be at the end of a piece about now.
    Reached,

    /// Begin a part at the playhead.
    Begin,
    /// Begin one at this second, on the graph.
    BeginAt(f64),
    /// End the part begun at the playhead.
    Finish,
    /// Whichever of the two comes next.
    Mark,
    GiveUp,
    /// These are the parts, as a hand on the graph or in the dialog left them.
    Place(Vec<Cut>),
    SetMode(PartsMode),
    Undo,
    Redo,

    /// Unmark the chosen part.
    Unmark,
    /// Unmark the part at this place among them.
    UnmarkAt(usize),
    /// The exact times of the parts, in a dialog.
    EditParts,

    Watch,
    StopWatching,
    Joint {
        forward: bool,
    },

    /// Open the save dialog, or bring it back while it saves.
    Save,
    Write {
        cut: Box<VideoCut>,
        wanted: PathBuf,
    },
    /// Hand the marked video to Big Video Converter with these changes.
    HandOver {
        changes: Vec<Change>,
    },
    CancelSaving,
    SavingProgress(f64),
    /// The new file, what went wrong, or neither when it was cancelled.
    SavingEnded(Result<PathBuf, Option<String>>),
    OpenSaved(PathBuf),
    DialogClosed,
    /// The window or the tray changed size.
    Relayout,
}

/// The cutting screen's state and widgets, which the shell owns.
pub(super) struct CutMode {
    /// Shared with the cutting keys.
    pub(super) active: Rc<Cell<bool>>,
    act: Rc<dyn Fn(CutAction)>,
    pub(super) marking: Marking,
    /// The player changes something a new video takes, cut or not.
    changes_video: bool,
    header: Option<header::CutHeader>,
    /// The file the marks belong to.
    file: Option<String>,
    /// The marks of the videos shown before, lost when the program ends.
    other_files: HashMap<String, Marks>,
    /// The new video being saved, or just saved while its dialog says so.
    saving: Option<Saving>,
    /// What the notice row says about the last video saved.
    told: Option<String>,
    /// What the dialog asks about, kept so it can come back while saving.
    request: Option<SaveRequest>,
    dialog: Option<SaveDialog>,
}

impl CutMode {
    /// The tray, for the controls bar, reporting through `act`.
    pub(super) fn new(act: Rc<dyn Fn(CutAction)>) -> Self {
        Self {
            active: Rc::default(),
            marking: Marking::new(&act),
            changes_video: false,
            header: None,
            file: None,
            other_files: HashMap::new(),
            saving: None,
            told: None,
            request: None,
            dialog: None,
            act,
        }
    }

    pub(super) fn tray_widget(&self) -> gtk::Widget {
        self.marking.tray.root.clone().upcast()
    }

    /// Put the buttons in `header` in place of `player`'s, and ask for
    /// [`CutAction::Relayout`] as `overlay` or the tray changes size.
    pub(super) fn install(
        &mut self,
        overlay: &gtk::Overlay,
        header: &adw::HeaderBar,
        player: Vec<gtk::Widget>,
    ) {
        let header = header::CutHeader::install(header, player, &self.act);
        self.marking.tray.hide_with_names(&header.title);
        self.header = Some(header);
        let (active, act) = (Rc::clone(&self.active), Rc::clone(&self.act));
        let tray = self.marking.tray.root.downgrade();
        let placed = Cell::new(None);
        // The overlay places its children on every change of size.
        overlay.connect_get_child_position(move |overlay, child| {
            if !tray.upgrade()?.is_ancestor(child) {
                return None;
            }
            // Opening insets the video before the bar hides its own rows, so
            // the first size seen each time asks again.
            let sizes = active.get().then(|| {
                let (_, height, ..) = child.measure(gtk::Orientation::Vertical, overlay.width());
                (overlay.width(), overlay.height(), height)
            });
            if placed.replace(sizes) != sizes && sizes.is_some() {
                act(CutAction::Relayout);
            }
            None
        });
    }

    /// Bring back the marks of `file`, and keep those of the video it
    /// replaces.
    fn show_file(&mut self, file: Option<String>) {
        if self.file == file {
            return;
        }
        let marks = file.as_ref().and_then(|file| self.other_files.remove(file));
        let left = std::mem::replace(&mut self.marking.marks, marks.unwrap_or_default());
        if let Some(left_file) = std::mem::replace(&mut self.file, file)
            && !left.is_untouched()
        {
            self.other_files.insert(left_file, left);
        }
    }

    /// The shown file is called `to` on disk: its marks stay with it.
    pub(super) fn follow_rename(&mut self, from: &str, to: &str) {
        if self.file.as_deref() == Some(from) {
            self.file = Some(to.to_owned());
        }
    }

    pub(super) fn set_paused(&self, paused: bool) {
        self.marking.tray.set_paused(paused);
    }

    /// Whether the keyboard focus is in one of the widgets that go away.
    fn has_focus(&self) -> bool {
        self.marking.tray.has_focus()
            || self
                .header
                .as_ref()
                .is_some_and(header::CutHeader::has_focus)
    }

    fn is_writing(&self) -> bool {
        matches!(self.saving, Some(Saving::Writing { .. }))
    }

    /// Show the marks and what is being done with them.
    fn show(&mut self, position: f64) {
        self.marking.show(position);
        self.show_header();
    }

    /// What a new video has: what the marks leave or, unmarked, all of one the
    /// player changes.
    fn new_video(&self) -> Option<Outcome> {
        let marks = &self.marking.marks;
        let whole = || marks.left().filter(|_| self.changes_video);
        marks.outcome().or_else(whole)
    }

    fn show_header(&self) {
        if let Some(header) = &self.header {
            let can_save =
                self.marking.marks.parts().pending().is_none() && self.new_video().is_some();
            header.show(can_save, self.saving.as_ref());
        }
    }
}

/// Send `fraction` on only when the percentage shown changes.
struct ProgressSteps {
    last: AtomicI64,
    sender: async_channel::Sender<f64>,
}

impl ProgressSteps {
    fn report(&self, fraction: f64) {
        let percent = (fraction * 100.0).round() as i64;
        if self.last.swap(percent, Ordering::Relaxed) != percent {
            // Closed once the shell is gone: the file is still finished.
            let _ = self.sender.try_send(fraction);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(not(miri))]
    #[ignore = "requires an isolated GTK session"]
    fn each_video_keeps_its_marks() {
        gtk::init().unwrap();
        adw::init().unwrap();
        let mut cut = CutMode::new(Rc::new(|_| {}));
        let show = |cut: &mut CutMode, file: Option<&str>| {
            cut.show_file(file.map(str::to_owned));
            cut.marking.marks.set_duration(60.0);
        };
        show(&mut cut, Some("/a.mkv"));
        cut.marking.marks.begin(5.0);
        cut.marking.marks.finish(10.0);
        cut.marking.marks.set_mode(PartsMode::Remove);

        show(&mut cut, Some("/b.mkv"));
        assert_eq!(cut.marking.marks.parts().ranges(), []);
        assert_eq!(cut.marking.marks.mode(), PartsMode::Keep);
        show(&mut cut, None);
        show(&mut cut, Some("/a.mkv"));
        assert_eq!(cut.marking.marks.parts().ranges(), [(5.0, 10.0)]);
        assert_eq!(cut.marking.marks.mode(), PartsMode::Remove);
        assert!(cut.marking.marks.can_undo(), "its steps come back too");

        cut.marking.marks.clear();
        assert_eq!(cut.new_video(), None, "it is the video there is");
        cut.changes_video = true;
        let whole = cut.new_video().unwrap();
        assert_eq!(whole.seconds(), 60.0);
        cut.marking.marks.undo();

        cut.follow_rename("/a.mkv", "/c.mkv");
        show(&mut cut, Some("/c.mkv"));
        assert_eq!(cut.marking.marks.parts().ranges(), [(5.0, 10.0)]);
    }
}
