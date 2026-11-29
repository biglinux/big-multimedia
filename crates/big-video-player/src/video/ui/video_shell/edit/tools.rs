//! The edit tools: a rail of buttons at the right edge of the video, and the
//! card one opens beside it, which looks like the settings panel.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use big_gtk_kit::tooltip;
use gtk::glib;

use super::EditAction;
use crate::i18n::i18n;

/// A rail button whose changes the saved video does not take: Adwaita's dim
/// level, which the panel's own `.dimmed` (90%, for text) would barely show.
const UNSAVED_OPACITY: f64 = 0.55;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Picture,
    Borders,
    Effects,
    Sound,
    Pauses,
    Stabilize,
}

impl Tool {
    const ALL: [Self; 6] = [
        Self::Picture,
        Self::Borders,
        Self::Effects,
        Self::Sound,
        Self::Pauses,
        Self::Stabilize,
    ];

    fn icon(self) -> &'static str {
        match self {
            Self::Picture => "image-x-generic-symbolic",
            Self::Borders => "zoom-in-symbolic",
            Self::Effects => "applications-graphics-symbolic",
            Self::Sound => "audio-speakers-symbolic",
            Self::Pauses => "media-playlist-consecutive-symbolic",
            Self::Stabilize => "camera-video-symbolic",
        }
    }

    pub(super) fn title(self) -> String {
        match self {
            Self::Picture => i18n("Picture"),
            Self::Borders => i18n("Crop and Rotate"),
            Self::Effects => i18n("Effects"),
            Self::Sound => i18n("Sound"),
            Self::Pauses => i18n("Find Pauses"),
            Self::Stabilize => i18n("Stabilize the Picture"),
        }
    }

    /// Whether the saved video takes this tool's changes: of the tools, only
    /// Picture's color reading reaches the converter.
    fn saved(self) -> bool {
        matches!(self, Self::Picture)
    }

    /// Why the saved video cannot take this tool's changes yet, and where the
    /// person can make them instead.
    fn limit(self) -> String {
        match self {
            Self::Picture => i18n(
                "Brightness, colors and looks are not saved yet: Big Video Converter does not take them from the player.",
            ),
            Self::Borders => i18n(
                "Cropping, rotating and mirroring are not saved yet: Big Video Converter does not take them from the player. Its own editor crops and rotates.",
            ),
            Self::Effects => i18n(
                "Effects are not saved yet: Big Video Converter does not take them from the player.",
            ),
            Self::Sound => i18n(
                "Sound changes are not saved yet: Big Video Converter does not take them from the player.",
            ),
            Self::Pauses => i18n(
                "Big Video Converter finds the pauses: save, then use Find Pauses in its editor.",
            ),
            Self::Stabilize => i18n(
                "Big Video Converter stabilizes the picture: save, then turn on Stabilization in its editor.",
            ),
        }
    }
}

/// `tool`'s limit, as a line over its page.
pub(super) fn limit_note(tool: Tool) -> gtk::Label {
    gtk::Label::builder()
        .label(tool.limit())
        .wrap(true)
        .xalign(0.0)
        .css_classes(["panel-backed"])
        .build()
}

pub(super) struct ToolRail {
    pub(super) root: gtk::Box,
    buttons: Vec<(Tool, gtk::ToggleButton)>,
    /// Set while the shell shows which tool is open, so it is not asked back.
    syncing: Rc<Cell<bool>>,
    /// The buttons' height in a column, measured while they last stood in one.
    column_height: Cell<i32>,
}

impl ToolRail {
    pub(super) fn new(act: &Rc<dyn Fn(EditAction)>) -> Self {
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .halign(gtk::Align::End)
            .valign(gtk::Align::Start)
            .margin_end(8)
            .css_classes([super::super::panel::SETTINGS_PANEL, "tool-rail"])
            .accessible_role(gtk::AccessibleRole::Toolbar)
            .visible(false)
            .build();
        root.update_property(&[gtk::accessible::Property::Label(&i18n("Edit tools"))]);
        let syncing = Rc::new(Cell::new(false));
        let buttons: Vec<(Tool, gtk::ToggleButton)> = Tool::ALL
            .into_iter()
            .map(|tool| {
                let button =
                    tooltip::icon_toggle_button(tool.icon(), &tool.title(), false, &["flat"]);
                if !tool.saved() {
                    let unsaved = i18n("Not saved yet");
                    button.set_opacity(UNSAVED_OPACITY);
                    button.set_tooltip_text(Some(&format!("{}\n{unsaved}", tool.title())));
                    button.update_property(&[gtk::accessible::Property::Description(&unsaved)]);
                }
                let act = Rc::clone(act);
                let syncing = Rc::clone(&syncing);
                button.connect_toggled(move |button| {
                    if !syncing.get() {
                        act(EditAction::Tool(button.is_active().then_some(tool)));
                    }
                });
                root.append(&button);
                (tool, button)
            })
            .collect();
        Self {
            root,
            buttons,
            syncing,
            column_height: Cell::new(0),
        }
    }

    /// Stand the buttons in a column while it fits in `room` pixels below the
    /// rail's top, else in a row, so the rail never reaches over the edit bar.
    pub(super) fn fit(&self, room: i32) {
        if self.root.orientation() == gtk::Orientation::Vertical {
            let (_, natural, _, _) = self.root.measure(gtk::Orientation::Vertical, -1);
            self.column_height.set(natural - self.root.margin_top());
        }
        let orientation = if self.column_height.get() <= room {
            gtk::Orientation::Vertical
        } else {
            gtk::Orientation::Horizontal
        };
        self.root.set_orientation(orientation);
    }

    /// The pixels from the window's right edge to the rail's left edge.
    pub(super) fn reach(&self) -> i32 {
        self.root.measure(gtk::Orientation::Horizontal, -1).1
    }

    /// The pixels from the window's top edge to the rail's bottom edge.
    pub(super) fn bottom(&self) -> i32 {
        self.root.measure(gtk::Orientation::Vertical, -1).1
    }

    /// Show `open` as the pressed tool.
    pub(super) fn show(&self, open: Option<Tool>) {
        self.syncing.set(true);
        for (tool, button) in &self.buttons {
            button.set_active(open == Some(*tool));
        }
        self.syncing.set(false);
    }

    /// Give the keyboard focus to `tool`'s button.
    pub(super) fn focus(&self, tool: Tool) {
        if let Some((_, button)) = self.buttons.iter().find(|(each, _)| *each == tool) {
            button.grab_focus();
        }
    }
}

/// Where a tool's card goes: `top` and `bottom` pixels from the window's top
/// and bottom edges, `end` pixels from its right edge, `width` wide.
#[derive(Clone, Copy)]
pub(super) struct CardPlace {
    pub(super) top: i32,
    pub(super) bottom: i32,
    pub(super) end: i32,
    pub(super) width: i32,
}

/// The card of the open tool: its title, whether the saved video takes its
/// changes, a close button and its page.
pub(super) struct EditCard {
    pub(super) revealer: gtk::Revealer,
    /// The width it takes where the window has room.
    width: i32,
    card: gtk::Box,
    title: gtk::Label,
    unsaved: gtk::Label,
    close: gtk::Button,
    scroller: gtk::ScrolledWindow,
}

impl EditCard {
    pub(super) fn new(act: &Rc<dyn Fn(EditAction)>, width: i32) -> Self {
        let title = gtk::Label::builder()
            .hexpand(true)
            .xalign(0.0)
            .css_classes(["heading"])
            .build();
        let unsaved = gtk::Label::builder()
            .label(i18n("Not saved yet"))
            .css_classes(["caption-heading", "warning"])
            .build();
        let close = tooltip::icon_button(
            "window-close-symbolic",
            &i18n("Close the tool"),
            &["flat", "circular"],
        );
        close.connect_clicked({
            let act = Rc::clone(act);
            move |_| act(EditAction::Tool(None))
        });
        let top = gtk::Box::builder()
            .spacing(6)
            .height_request(34)
            .margin_top(8)
            .margin_start(12)
            .margin_end(8)
            .build();
        top.append(&title);
        top.append(&unsaved);
        top.append(&close);
        let (card, scroller, revealer) = super::super::panel::side_card(
            &top,
            &[super::super::panel::SETTINGS_PANEL, "edit-card"],
        );
        card.set_width_request(width);
        card.set_valign(gtk::Align::Start);
        // A generic box takes no name: a group is announced as focus enters it.
        card.set_property("accessible-role", gtk::AccessibleRole::Group);
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed({
            let act = Rc::clone(act);
            move |_, key, _, _| {
                if key == gtk::gdk::Key::Escape {
                    act(EditAction::Tool(None));
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
        });
        card.add_controller(keys);
        revealer.connect_child_revealed_notify({
            let (card, title, scroller, close) = (
                card.downgrade(),
                title.downgrade(),
                scroller.downgrade(),
                close.downgrade(),
            );
            move |revealer| {
                if revealer.is_child_revealed()
                    && let (Some(card), Some(title), Some(scroller), Some(close)) = (
                        card.upgrade(),
                        title.upgrade(),
                        scroller.upgrade(),
                        close.upgrade(),
                    )
                {
                    present(&card, &title, &close, &scroller);
                }
            }
        });
        Self {
            revealer,
            width,
            card,
            title,
            unsaved,
            close,
            scroller,
        }
    }

    pub(super) fn width(&self) -> i32 {
        self.width
    }

    /// Open the card on `tool`'s `page`, described by its `note`, at `place`.
    pub(super) fn open(&self, tool: Tool, page: &gtk::Widget, note: &gtk::Label, place: CardPlace) {
        self.place(place);
        self.title.set_label(&tool.title());
        self.unsaved.set_visible(!tool.saved());
        big_gtk_kit::accessible::relate(
            &self.card,
            gtk::AccessibleRelation::DescribedBy,
            &[note.upcast_ref()],
        );
        let wrapper = super::super::panel::page_box();
        wrapper.append(page);
        self.scroller.set_child(Some(&wrapper));
        self.scroller.vadjustment().set_value(0.0);
        self.revealer.set_reveal_child(true);
        // A card sliding in is presented once it is in.
        if self.revealer.is_child_revealed() {
            present(&self.card, &self.title, &self.close, &self.scroller);
        }
    }

    /// The height the card's head and whole page take at `width`.
    pub(super) fn natural_height(&self, width: i32) -> i32 {
        self.card.measure(gtk::Orientation::Vertical, width).1
    }

    pub(super) fn place(&self, place: CardPlace) {
        self.revealer.set_margin_top(place.top);
        self.revealer.set_margin_bottom(place.bottom);
        self.revealer.set_margin_end(place.end);
        self.card.set_width_request(place.width);
    }

    pub(super) fn has_focus_within(&self) -> bool {
        self.card
            .state_flags()
            .contains(gtk::StateFlags::FOCUS_WITHIN)
    }

    pub(super) fn close(&self) {
        self.revealer.set_reveal_child(false);
        self.scroller.set_child(None::<&gtk::Widget>);
    }
}

/// Name the shown `card` after its `title` and focus its page. Named by text,
/// not by the title label, whose new text Orca misses, and only once shown:
/// GTK gives assistive technology an empty name for a widget sliding in.
fn present(
    card: &gtk::Box,
    title: &gtk::Label,
    close: &gtk::Button,
    scroller: &gtk::ScrolledWindow,
) {
    card.update_property(&[gtk::accessible::Property::Label(&title.label())]);
    focus_page(close, scroller);
}

/// Focus the first control of the page in `scroller`, as the settings panel
/// does, or the card's `close` button when the page leads with no enabled one.
/// Asked of the scroller itself, GTK would focus the scroller; a selectable
/// label taking the focus is no control.
fn focus_page(close: &gtk::Button, scroller: &gtk::ScrolledWindow) {
    let page = scroller
        .child()
        .and_downcast::<gtk::Viewport>()
        .and_then(|viewport| viewport.child());
    let on_control = page.is_some_and(|page| page.child_focus(gtk::DirectionType::TabForward))
        && !close
            .root()
            .and_then(|root| root.focus())
            .is_some_and(|focus| focus.is::<gtk::Label>());
    if !on_control {
        close.grab_focus();
    }
}
