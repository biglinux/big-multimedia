//! Edit mode: the player as the one place to edit a video. The person marks
//! the cuts to keep or remove on the edit bar (New Cut and End the Cut Here,
//! a drag over the thumbnail strip, or the silences found in the sound),
//! adjusts them on the Cuts card, opens the tools on the rail beside the
//! video, and Save hands the file and the cuts to the converter.
//! [`shell`] is the shell side: entering and leaving, marking at the live mpv
//! position, the tools and the hand-off.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

mod bar;
pub(super) mod clock;
mod cuts_page;
mod fly_in;
mod header;
pub(super) mod parts;
mod save_dialog;
pub(super) mod save_plan;
pub(super) mod shell;
mod silences;
mod strip;
mod tool_pages;
mod tools;

pub(super) use parts::{Edge, PartsMode};
use save_plan::SaveTarget;
pub(super) use tools::Tool;

/// What the person does in edit mode, sent to the shell.
#[derive(Clone, Debug)]
pub enum EditAction {
    /// The controls bar's Edit button or its window action.
    Toggle,
    /// Close Editor: back to playing; the cuts stay for this video.
    Leave,
    /// Escape: close the open card, else give up the cut begun, else leave.
    Escape,
    /// New Cut (I): a cut starts at the playhead.
    NewCut,
    /// End the Cut Here (O): the cut begun ends at the playhead.
    FinishCut,
    /// Give up the cut begun.
    GiveUpCut,
    /// A drag over the strip's pictures marked a cut from `start` to `end`.
    DragCut {
        start: f64,
        end: f64,
    },
    /// Delete cut `id`.
    RemovePart(u64),
    /// Play cut `id` and pause at its end.
    PlayPart(u64),
    Select(u64),
    Seek(f64),
    /// A handle on the strip moved an end of cut `id` to `time`.
    MoveEdge {
        id: u64,
        edge: Edge,
        time: f64,
    },
    /// A time field's frame buttons on cut `id`.
    StepEdge {
        id: u64,
        edge: Edge,
        frames: i64,
    },
    /// A time typed in a time field of cut `id`.
    TypeEdge {
        id: u64,
        edge: Edge,
        time: f64,
    },
    SetMode(PartsMode),
    /// Open a tool's card, or close it.
    Tool(Option<Tool>),
    /// Open the Cuts card, at Cut Silences when `silences`, or close it when
    /// it shows that already.
    Cuts {
        silences: bool,
    },
    /// The card's close button: close whatever it shows.
    CloseCard,
    /// The least pause Cut Silences looks for, in seconds.
    SetPauseLength(f64),
    /// How readily Cut Silences hears a voice, 1 (sensitive) to 5 (strict).
    SetVoiceSensitivity(u8),
    DetectSilences,
    CancelSilences,
    /// The silence search measured this fraction of the video.
    SilenceProgress(f64),
    /// The silence search ended: how many pauses it found and the speech
    /// between them, or what went wrong.
    SilencesFound(Result<(usize, Vec<(f64, f64)>), String>),
    /// Open the Save dialog.
    Save,
    /// The window or the controls bar holding the edit bar changed size.
    Relayout,
    /// The Save dialog's main button: save `target` in its converter, keeping
    /// `ranges` (all when empty) of `file`, the file playing when the dialog
    /// opened.
    Handoff {
        target: SaveTarget,
        ranges: Vec<(f64, f64)>,
        file: Option<String>,
    },
}

/// The edit-mode state and widgets the shell owns.
pub(super) struct EditMode {
    /// Shared with the edit keys.
    pub(super) active: Rc<Cell<bool>>,
    /// How edit mode's widgets report to the shell.
    act: Rc<dyn Fn(EditAction)>,
    parts: parts::Parts,
    mode: PartsMode,
    bar: bar::EditBar,
    rail: tools::ToolRail,
    card: tools::EditCard,
    header: Option<header::EditHeader>,
    tool: Option<Tool>,
    /// The Cuts card's page, alive while the card shows it, and whether it
    /// shows Cut Silences.
    cuts: Option<(cuts_page::CutsPage, bool)>,
    /// The Effects tool's page, alive while its card shows it.
    effects: Option<relm4::Controller<crate::video::ui::filters::VideoFiltersDialog>>,
    /// The file `parts`, `mode` and `stabilize` belong to.
    file: Option<String>,
    /// The edits of the videos shown before, lost when the program ends.
    other_files: HashMap<String, KeptEdit>,
    /// Play the part: pause when playback reaches this time.
    play_until: Option<f64>,
    /// Whether the Stabilize tool asks the saved video for a steadied picture.
    stabilize: Rc<Cell<bool>>,
    silence: SilenceState,
    /// The least pause Cut Silences looks for, in seconds.
    pause_length: f64,
    /// How readily Cut Silences hears a voice, 1 (sensitive) to 5 (strict).
    voice_sensitivity: u8,
}

/// What was marked on a video that is not playing.
struct KeptEdit {
    parts: parts::Parts,
    mode: PartsMode,
    stabilize: bool,
}

/// Where Cut Silences stands.
#[derive(Default)]
enum SilenceState {
    #[default]
    Ready,
    Searching {
        search: silences::SilenceSearch,
        fraction: f64,
        started: std::time::Instant,
    },
    Found {
        silences: usize,
        cuts: usize,
    },
    Failed(String),
}

impl EditMode {
    /// The edit widgets, reporting through `act`; the bar goes in the controls
    /// bar, the rail and card over the video.
    pub(super) fn new(act: Rc<dyn Fn(EditAction)>, card_width: i32) -> Self {
        Self {
            active: Rc::new(Cell::new(false)),
            act: Rc::clone(&act),
            parts: parts::Parts::default(),
            mode: PartsMode::Keep,
            bar: bar::EditBar::new(&act),
            rail: tools::ToolRail::new(&act),
            card: tools::EditCard::new(&act, card_width),
            header: None,
            tool: None,
            cuts: None,
            effects: None,
            file: None,
            other_files: HashMap::new(),
            play_until: None,
            stabilize: Rc::default(),
            silence: SilenceState::Ready,
            pause_length: 1.0,
            voice_sensitivity: silences::DEFAULT_VOICE_SENSITIVITY,
        }
    }

    /// Bring back what was marked on `file`, and keep the marks of the video
    /// it replaces.
    fn show_file(&mut self, file: Option<String>) {
        if self.file == file {
            return;
        }
        let kept = file.as_ref().and_then(|file| self.other_files.remove(file));
        let left = KeptEdit {
            parts: std::mem::take(&mut self.parts),
            mode: std::mem::replace(&mut self.mode, PartsMode::Keep),
            stabilize: self.stabilize.replace(false),
        };
        if let Some(left_file) = std::mem::replace(&mut self.file, file)
            && (left.stabilize || !left.parts.list().is_empty() || left.parts.pending().is_some())
        {
            self.other_files.insert(left_file, left);
        }
        if let Some(kept) = kept {
            self.parts = kept.parts;
            self.mode = kept.mode;
            self.stabilize.set(kept.stabilize);
        }
    }

    /// The shown file is called `to` on disk: its marks stay with it.
    pub(super) fn follow_rename(&mut self, from: &str, to: &str) {
        if self.file.as_deref() == Some(from) {
            self.file = Some(to.to_owned());
        }
    }

    /// Start from the parts marked on the cutting screen, unless this video
    /// already has some here.
    pub(super) fn take_marks(&mut self, parts: &parts::Parts, mode: PartsMode) {
        if self.parts.list().is_empty() && self.parts.pending().is_none() {
            self.parts = parts.clone();
            self.mode = mode;
        }
    }

    pub(super) fn bar_widget(&self) -> gtk::Widget {
        use gtk::prelude::*;
        self.bar.root.clone().upcast()
    }

    /// Whether the keyboard focus is in one of edit mode's own widgets,
    /// which hide when it ends.
    fn has_focus(&self) -> bool {
        use gtk::prelude::*;
        let within =
            |widget: &gtk::Widget| widget.state_flags().contains(gtk::StateFlags::FOCUS_WITHIN);
        within(self.bar.root.upcast_ref())
            || within(self.rail.root.upcast_ref())
            || self.card.has_focus_within()
            || self
                .header
                .as_ref()
                .is_some_and(header::EditHeader::has_focus)
    }

    /// Put the rail and the card over the video in `overlay`, and the edit
    /// buttons in `header` in place of `player`'s.
    pub(super) fn install(
        &mut self,
        overlay: &gtk::Overlay,
        header: &adw::HeaderBar,
        player: Vec<gtk::Widget>,
        act: &Rc<dyn Fn(EditAction)>,
    ) {
        overlay.add_overlay(&self.card.revealer);
        overlay.add_overlay(&self.rail.root);
        self.header = Some(header::EditHeader::install(header, player, act));
        self.follow_sizes(overlay, act);
    }

    /// Ask for [`EditAction::Relayout`] as `overlay` or the controls bar holding
    /// the edit bar changes size while editing, and once the bar is back to its
    /// own height after leaving: the overlay places its children on every change.
    fn follow_sizes(&self, overlay: &gtk::Overlay, act: &Rc<dyn Fn(EditAction)>) {
        use gtk::prelude::*;
        let (active, bar, act) = (
            Rc::clone(&self.active),
            self.bar.root.downgrade(),
            Rc::clone(act),
        );
        let placed = Cell::new(None);
        overlay.connect_get_child_position(move |overlay, child| {
            let bar = bar.upgrade()?;
            if !bar.is_ancestor(child) || (!active.get() && placed.get().is_none()) {
                return None;
            }
            if !active.get() && !shows_edit_bar(&bar) {
                placed.set(None);
                act(EditAction::Relayout);
                return None;
            }
            let (_, height, _, _) = child.measure(gtk::Orientation::Vertical, overlay.width());
            let sizes = Some((overlay.width(), overlay.height(), height));
            if placed.replace(sizes) != sizes {
                act(EditAction::Relayout);
            }
            None
        });
    }
}

/// Whether the controls bar's stack holding `bar` still shows it, fully or
/// fading out to the seek row.
fn shows_edit_bar(bar: &gtk::Box) -> bool {
    use gtk::prelude::*;
    bar.parent()
        .and_downcast::<gtk::Stack>()
        .is_some_and(|stack| {
            stack.is_transition_running()
                || stack.visible_child().as_ref() == Some(bar.upcast_ref())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(not(miri))]
    #[ignore = "requires an isolated GTK session"]
    fn each_video_keeps_its_cuts() {
        gtk::init().unwrap();
        adw::init().unwrap();
        let mut edit = EditMode::new(Rc::new(|_| {}), 300);
        let show = |edit: &mut EditMode, file: Option<&str>| {
            edit.show_file(file.map(str::to_string));
            edit.parts.set_duration(60.0);
        };
        show(&mut edit, Some("/a.mkv"));
        edit.parts.begin(5.0);
        edit.parts.finish(10.0);
        edit.mode = PartsMode::Remove;
        edit.stabilize.set(true);
        show(&mut edit, Some("/a.mkv"));
        assert_eq!(edit.parts.ranges(), [(5.0, 10.0)], "loaded again");

        show(&mut edit, Some("/b.mkv"));
        assert_eq!(edit.parts.ranges(), []);
        assert_eq!(edit.mode, PartsMode::Keep);
        assert!(!edit.stabilize.get());
        edit.parts.begin(20.0);
        show(&mut edit, None);
        assert_eq!(edit.parts.pending(), None);

        show(&mut edit, Some("/a.mkv"));
        assert_eq!(edit.parts.ranges(), [(5.0, 10.0)]);
        assert_eq!(edit.mode, PartsMode::Remove);
        assert!(edit.stabilize.get());
        show(&mut edit, Some("/b.mkv"));
        assert_eq!(edit.parts.pending(), Some(20.0), "a cut only begun");
    }
}
