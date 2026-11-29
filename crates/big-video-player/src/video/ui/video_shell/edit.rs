//! Edit mode: the player as the one place to edit a video. The person marks
//! the parts to keep or remove on the edit bar (I and O, or the handles on
//! the thumbnail strip), opens the tools on the rail beside the video, and
//! Save hands the file and the parts to the converter, which does the work.
//! [`shell`] is the shell side: entering and leaving, marking at the live mpv
//! position, the tools and the hand-off.

use std::cell::Cell;
use std::rc::Rc;

mod bar;
mod clock;
mod header;
mod parts;
mod save_dialog;
mod save_plan;
mod shell;
mod silences;
mod strip;
mod tool_pages;
mod tools;

pub(super) use parts::{Edge, PartsMode};
pub(super) use tools::Tool;

/// What the person does in edit mode, sent to the shell.
#[derive(Clone, Debug)]
pub enum EditAction {
    /// The controls bar's Edit button or its window action.
    Toggle,
    /// Close Editor: back to playing; the parts stay for this video.
    Leave,
    /// Escape: close the open tool, else leave.
    Escape,
    /// I: the selected part starts at the playhead, or a part starts there.
    MarkStart,
    /// O: the selected part ends at the playhead, or a part ends there.
    MarkEnd,
    /// A new part from the playhead.
    AddPart,
    /// Unmark the selected part.
    RemovePart,
    /// Play the selected part and pause at its end.
    PlayPart,
    Select(u64),
    Seek(f64),
    /// A handle on the strip moved an end of part `id` to `time`.
    MoveEdge {
        id: u64,
        edge: Edge,
        time: f64,
    },
    /// A time field's frame buttons.
    StepEdge {
        edge: Edge,
        frames: i64,
    },
    /// A time typed in a time field.
    TypeEdge {
        edge: Edge,
        time: f64,
    },
    SetMode(PartsMode),
    /// Open a tool's card, or close it.
    Tool(Option<Tool>),
    /// Open the Save dialog.
    Save,
    /// The window or the controls bar holding the edit bar changed size.
    Relayout,
    /// The Save dialog's main button: open `program` keeping `ranges` (all
    /// when empty).
    Handoff {
        program: &'static str,
        ranges: Vec<(f64, f64)>,
    },
}

/// The edit-mode state and widgets the shell owns.
pub(super) struct EditMode {
    /// Shared with the OSD, which stays shown, and the edit keys.
    pub(super) active: Rc<Cell<bool>>,
    parts: parts::Parts,
    mode: PartsMode,
    bar: bar::EditBar,
    rail: tools::ToolRail,
    card: tools::EditCard,
    header: Option<header::EditHeader>,
    tool: Option<Tool>,
    /// The Effects tool's page, alive while its card shows it.
    effects: Option<relm4::Controller<crate::video::ui::filters::VideoFiltersDialog>>,
    /// Play the part: pause when playback reaches this time.
    play_until: Option<f64>,
    /// What the Stabilize and Find Pauses tools ask of the saved video.
    choices: Rc<Cell<save_plan::ToolChoices>>,
}

impl EditMode {
    /// The edit widgets, reporting through `act`; the bar goes in the controls
    /// bar, the rail and card over the video.
    pub(super) fn new(act: Rc<dyn Fn(EditAction)>, card_width: i32) -> Self {
        Self {
            active: Rc::new(Cell::new(false)),
            parts: parts::Parts::default(),
            mode: PartsMode::Keep,
            bar: bar::EditBar::new(&act),
            rail: tools::ToolRail::new(&act),
            card: tools::EditCard::new(&act, card_width),
            header: None,
            tool: None,
            effects: None,
            play_until: None,
            choices: Rc::default(),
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
