//! A converter's options: rows that show their value, each opening a card
//! beside it to change it.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use big_gtk_kit::hover_card::{CardEvent, HoverCards};
use big_gtk_kit::side_card::{CARD_WIDTH, ValueRow, tile};
use big_gtk_kit::widget_tree::{children, descendants};
use big_media_widgets::theme::set_class;
use gtk::glib;

/// Rows moving under a still pointer are not the pointer reaching them.
const SCROLL_QUIET: Duration = Duration::from_millis(300);

/// A choice in a card.
#[derive(Debug, Clone)]
pub struct Choice<Change> {
    /// What it is called.
    pub name: String,
    /// What tells it apart, or nothing.
    pub detail: String,
    /// What taking it does.
    pub change: Change,
}

impl<Change> Choice<Change> {
    /// One told by its name alone.
    #[must_use]
    pub fn plain(name: String, change: Change) -> Self {
        Self {
            name,
            detail: String::new(),
            change,
        }
    }
}

/// An option: its row, and the choices in its card.
pub struct OptionRow {
    row: ValueRow,
    tiles: gtk::Grid,
}

impl OptionRow {
    /// One without a value or choices yet.
    #[must_use]
    pub fn new(icon: &str, title: &str) -> Self {
        let row = ValueRow::new(icon, title);
        // The row stretches its icon, whose background is a circle.
        for image in descendants(&row.row).filter(ObjectExt::is::<gtk::Image>) {
            image.set_valign(gtk::Align::Center);
        }
        // A long value takes width from the title, which would break its words.
        let labels = descendants(&row.row).filter_map(|one| one.downcast::<gtk::Label>().ok());
        for label in labels {
            label.set_wrap_mode(gtk::pango::WrapMode::Word);
        }
        let tiles = gtk::Grid::builder()
            .row_spacing(6)
            .column_spacing(6)
            .column_homogeneous(true)
            .accessible_role(gtk::AccessibleRole::Group)
            .build();
        tiles.update_property(&[gtk::accessible::Property::Label(title)]);
        Self { row, tiles }
    }

    /// The row, for a list.
    #[must_use]
    pub fn row(&self) -> &adw::ActionRow {
        &self.row.row
    }

    /// Where the choices are.
    #[must_use]
    pub fn grid(&self) -> &gtk::Grid {
        &self.tiles
    }

    /// The choices, in order.
    #[must_use]
    pub fn tiles(&self) -> Vec<gtk::CheckButton> {
        children(&self.tiles)
            .filter_map(|child| child.downcast().ok())
            .collect()
    }

    /// Offer `choices` in `columns`, those at `wide` a line each. `chosen` runs
    /// for each choice taken, the one [`Self::show`] marks included.
    pub fn offer<Change: Clone + 'static>(
        &self,
        choices: Vec<Choice<Change>>,
        columns: i32,
        wide: &[usize],
        chosen: impl Fn(Change) + Clone + 'static,
    ) {
        for old in children(&self.tiles).collect::<Vec<_>>() {
            self.tiles.remove(&old);
        }
        let mut group: Option<gtk::CheckButton> = None;
        let (mut column, mut line) = (0, 0);
        for (index, choice) in choices.into_iter().enumerate() {
            let tile = tile(&choice.name, &choice.detail);
            tile.set_group(group.as_ref());
            let chosen = chosen.clone();
            tile.connect_toggled(move |tile| {
                if tile.is_active() {
                    chosen(choice.change.clone());
                }
            });
            let is_wide = wide.contains(&index);
            if is_wide && column > 0 {
                (column, line) = (0, line + 1);
            }
            let span = if is_wide { columns } else { 1 };
            self.tiles.attach(&tile, column, line, span, 1);
            column += span;
            if column >= columns {
                (column, line) = (0, line + 1);
            }
            group = Some(tile);
        }
    }

    /// Mark the choice at `index`, if it is one of them, and say its `value`; or
    /// `unavailable`, why it cannot be changed.
    pub fn show(&self, index: impl Into<Option<usize>>, value: &str, unavailable: Option<&str>) {
        let index = index.into();
        for (place, tile) in self.tiles().iter().enumerate() {
            if Some(place) == index || index.is_none() {
                tile.set_active(index.is_some());
            }
        }
        self.row
            .set_value(if unavailable.is_none() { value } else { "" });
        self.row().set_sensitive(unavailable.is_none());
        self.row().set_subtitle(unavailable.unwrap_or_default());
    }

    /// Tell a row that changes what is made from those that do not.
    pub fn mark_applied(&self, is_applied: bool) {
        set_class(self.row(), "applied", is_applied);
    }

    /// What its card holds: `description`, the choices and, in a list of their
    /// own, `more`.
    #[must_use]
    pub fn card(&self, description: &str, more: &[&adw::PreferencesRow]) -> gtk::Widget {
        let about = gtk::Label::builder()
            .label(description)
            .xalign(0.0)
            .wrap(true)
            .max_width_chars(36)
            .css_classes(["dimmed"])
            .build();
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .css_classes(["side-card-content"])
            .build();
        content.append(&about);
        content.append(&self.tiles);
        if let [first, ..] = more {
            let list = option_list();
            for row in more {
                list.append(*row);
            }
            if more.len() == 1 {
                // The list goes with its only row.
                first
                    .bind_property("visible", &list, "visible")
                    .flags(glib::BindingFlags::SYNC_CREATE)
                    .build();
            }
            content.append(&list);
        }
        adw::Clamp::builder()
            .child(&content)
            .maximum_size(CARD_WIDTH)
            .tightening_threshold(CARD_WIDTH)
            .build()
            .upcast()
    }
}

/// A list of option rows.
#[must_use]
pub fn option_list() -> gtk::ListBox {
    gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build()
}

/// The column of options and the cards of its rows.
pub struct OptionCards {
    widget: gtk::ScrolledWindow,
    rows: Vec<(adw::ActionRow, gtk::Widget)>,
    cards: HoverCards,
    scrolled_at: Rc<Cell<Option<Instant>>>,
    /// Set while a row is brought into view for its card, which stays.
    is_revealing: Rc<Cell<bool>>,
}

/// The chosen one of the options in `content`.
#[must_use]
pub fn current_choice(content: &impl IsA<gtk::Widget>) -> Option<gtk::CheckButton> {
    descendants(content)
        .filter_map(|widget| widget.downcast::<gtk::CheckButton>().ok())
        .find(gtk::CheckButton::is_active)
}

impl OptionCards {
    /// Scroll `column`, which holds the rows, each here with what its card
    /// holds. The cards show on `layer`, which covers the window. What `emit`
    /// is told goes to [`Self::handle`].
    pub fn new(
        layer: &gtk::Overlay,
        column: &gtk::Box,
        rows: Vec<(adw::ActionRow, gtk::Widget)>,
        emit: impl Fn(CardEvent) + Clone + 'static,
    ) -> Self {
        let widget = gtk::ScrolledWindow::builder()
            .child(column)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();
        let scrolled_at = Rc::new(Cell::new(None));
        let is_revealing = Rc::new(Cell::new(false));
        widget.vadjustment().connect_value_changed({
            let scrolled_at = Rc::clone(&scrolled_at);
            let is_revealing = Rc::clone(&is_revealing);
            let emit = emit.clone();
            move |_| {
                if is_revealing.get() {
                    return;
                }
                scrolled_at.set(Some(Instant::now()));
                emit(CardEvent::Close);
            }
        });
        for (index, (row, _)) in rows.iter().enumerate() {
            let emit = emit.clone();
            row.connect_activated(move |_| emit(CardEvent::Activated(index)));
        }
        let anchors = rows.iter().map(|(row, _)| row.clone().upcast()).collect();
        let contents = rows.iter().map(|(_, content)| content.clone()).collect();
        let cards = HoverCards::new(layer, anchors, contents, emit);
        Self {
            widget,
            rows,
            cards,
            scrolled_at,
            is_revealing,
        }
    }

    /// The scrolling column.
    #[must_use]
    pub fn widget(&self) -> &gtk::ScrolledWindow {
        &self.widget
    }

    /// The row whose card is open.
    #[must_use]
    pub fn open(&self) -> Option<usize> {
        self.cards.open()
    }

    /// Open, keep or close a card. One the keyboard or a click opened takes the
    /// focus, on its current choice.
    pub fn handle(&mut self, event: CardEvent) {
        let is_moving = |at: Instant| at.elapsed() < SCROLL_QUIET;
        match event {
            CardEvent::Entered(_) if self.scrolled_at.get().is_some_and(is_moving) => return,
            CardEvent::Activated(index) => self.reveal(index),
            _ => {}
        }
        if self.cards.handle(event)
            && let Some(open) = self.cards.open()
        {
            let content = &self.rows[open].1;
            if !current_choice(content).is_some_and(|chosen| chosen.grab_focus()) {
                content.child_focus(gtk::DirectionType::TabForward);
            }
        }
    }

    /// Bring a row cut by the edge into view at once. GTK does it for the
    /// focus a click gives, but over several frames, each closing the card.
    fn reveal(&self, index: usize) {
        let Some(bounds) = self.rows[index].0.compute_bounds(&self.widget) else {
            return;
        };
        let (top, bottom) = (
            f64::from(bounds.y()),
            f64::from(bounds.y() + bounds.height()),
        );
        let scroll = self.widget.vadjustment();
        let past = (bottom - scroll.page_size()).max(0.0) + top.min(0.0);
        self.is_revealing.set(true);
        scroll.set_value(scroll.value() + past);
        self.is_revealing.set(false);
    }

    /// Close the open card.
    pub fn close(&mut self) {
        self.cards.close();
    }
}
