//! A level set with a slider and said in words, with an undo that shows only
//! away from normal. While its slider moves, the settings panel steps aside
//! so the video shows: every widget but the row goes see-through.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::glib;

use crate::i18n::i18n;

/// How long the panel stays aside after the slider last moved.
const SETTLE: Duration = Duration::from_millis(900);
/// The style class of the settings panel's card.
const PANEL_CLASS: &str = "settings-panel";

/// One level row: its root goes in a boxed list.
pub(crate) struct LevelRow {
    pub root: gtk::ListBoxRow,
    pub adjustment: gtk::Adjustment,
}

/// What a row adjusts and how it says it.
pub(crate) struct LevelSpec {
    pub title: String,
    pub subtitle: Option<String>,
    pub range: (f64, f64, f64),
    pub normal: f64,
    pub initial: f64,
    /// The level in words.
    pub words: fn(f64) -> String,
}

impl LevelRow {
    pub(crate) fn new(spec: LevelSpec) -> Self {
        let (min, max, step) = spec.range;
        let adjustment = gtk::Adjustment::new(
            spec.initial.clamp(min, max),
            min,
            max,
            step,
            step * 10.0,
            0.0,
        );
        let (line, value, undo) = heading_line(&spec);

        let scale = big_gtk_kit::slider::build(
            gtk::Scale::builder()
                .adjustment(&adjustment)
                .draw_value(false)
                .hexpand(true),
        );
        scale.update_property(&[gtk::accessible::Property::Label(&spec.title)]);
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .margin_top(10)
            .margin_bottom(6)
            .margin_start(12)
            .margin_end(6)
            .build();
        content.append(&line);
        content.append(&scale);
        let root = gtk::ListBoxRow::builder()
            .activatable(false)
            .selectable(false)
            .focusable(false)
            .child(&content)
            .css_classes(["level-row"])
            .build();

        let (normal, words) = (spec.normal, spec.words);
        // Held by the adjustment, which the slider holds: weak, or a cycle.
        let show = glib::clone!(
            #[weak]
            value,
            #[weak]
            scale,
            #[weak]
            undo,
            move |adjustment: &gtk::Adjustment| {
                let level = adjustment.value();
                let text = words(level);
                value.set_label(&text);
                scale.update_property(&[gtk::accessible::Property::ValueText(&text)]);
                undo.set_visible((level - normal).abs() > adjustment.step_increment() / 2.0);
            }
        );
        show(&adjustment);
        adjustment.connect_value_changed(show);
        undo.connect_clicked(glib::clone!(
            #[weak]
            adjustment,
            move |_| adjustment.set_value(normal)
        ));
        step_aside_while_moving(&root, &adjustment);
        Self { root, adjustment }
    }
}

/// The row's first line: title and subtitle, the level in words, and the
/// undo, which keeps its room while hidden so the words never move.
fn heading_line(spec: &LevelSpec) -> (gtk::Box, gtk::Label, gtk::Button) {
    let titles = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .hexpand(true)
        .build();
    titles.append(&gtk::Label::builder().label(&spec.title).xalign(0.0).build());
    if let Some(subtitle) = &spec.subtitle {
        titles.append(
            &gtk::Label::builder()
                .label(subtitle)
                .xalign(0.0)
                .wrap(true)
                .css_classes(["caption", "dimmed"])
                .build(),
        );
    }
    let value = gtk::Label::builder()
        .css_classes(["dimmed"])
        .valign(gtk::Align::Start)
        .build();
    let undo = big_gtk_kit::tooltip::icon_button(
        "edit-undo-symbolic",
        &i18n("Back to Normal: {setting}").replace("{setting}", &spec.title),
        &["flat", "circular"],
    );
    let undo_room = gtk::Box::builder()
        .width_request(34)
        .height_request(34)
        .valign(gtk::Align::Start)
        .build();
    undo_room.append(&undo);
    let line = gtk::Box::builder().spacing(8).build();
    line.append(&titles);
    line.append(&value);
    line.append(&undo_room);
    (line, value, undo)
}

/// A boxed list holding `rows`.
pub(crate) fn level_list<'a>(rows: impl IntoIterator<Item = &'a LevelRow>) -> gtk::ListBox {
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    for row in rows {
        list.append(&row.root);
    }
    list
}

/// Words for a level from -100 to 100 around 0.
pub(crate) fn level_words(level: f64) -> String {
    match level.round() as i64 {
        0 => i18n("Normal"),
        1..=25 => i18n("A little more"),
        26..=60 => i18n("More"),
        61.. => i18n("Much more"),
        -25..=-1 => i18n("A little less"),
        -60..=-26 => i18n("Less"),
        _ => i18n("Much less"),
    }
}

/// While the person moves `row`'s slider, by pointer or keys, the settings
/// panel shows only that row; it comes back once the slider rests.
fn step_aside_while_moving(row: &gtk::ListBoxRow, adjustment: &gtk::Adjustment) {
    let settle = Rc::new(big_gtk_kit::timer::OnceTimer::new());
    let pressed = Rc::new(Cell::new(false));
    let press = gtk::GestureClick::builder()
        .propagation_phase(gtk::PropagationPhase::Capture)
        .build();
    press.connect_pressed(glib::clone!(
        #[weak]
        row,
        #[strong]
        pressed,
        #[strong]
        settle,
        move |_, _, _, _| {
            pressed.set(true);
            settle.cancel();
            set_aside(&row, true);
        }
    ));
    press.connect_released(glib::clone!(
        #[weak]
        row,
        #[strong]
        pressed,
        #[strong]
        settle,
        move |_, _, _, _| {
            pressed.set(false);
            come_back_later(&row, &settle);
        }
    ));
    row.add_controller(press);
    adjustment.connect_value_changed(glib::clone!(
        #[weak]
        row,
        move |_| {
            // Keys, not a look or a reset chosen elsewhere: the focus is in the row.
            if !pressed.get() && row.focus_child().is_some() {
                set_aside(&row, true);
                come_back_later(&row, &settle);
            }
        }
    ));
}

fn come_back_later(row: &gtk::ListBoxRow, settle: &big_gtk_kit::timer::OnceTimer) {
    let row = row.downgrade();
    settle.arm(SETTLE, move || {
        if let Some(row) = row.upgrade() {
            set_aside(&row, false);
        }
    });
}

/// Make everything in the panel but `row` see-through, or show it all again.
fn set_aside(row: &gtk::ListBoxRow, aside: bool) {
    let Some(card) = panel_card(row) else {
        return;
    };
    let opacity = if aside { 0.0 } else { 1.0 };
    let mut child: gtk::Widget = row.clone().upcast();
    while let Some(parent) = child.parent() {
        for sibling in big_gtk_kit::widget_tree::children(&parent) {
            if sibling != child {
                sibling.set_opacity(opacity);
            }
        }
        if parent == card {
            break;
        }
        child = parent;
    }
    if aside {
        card.add_css_class("peek");
        row.add_css_class("keep");
    } else {
        card.remove_css_class("peek");
        row.remove_css_class("keep");
    }
}

/// The settings panel's card holding `widget`.
fn panel_card(widget: &impl IsA<gtk::Widget>) -> Option<gtk::Widget> {
    let mut current = widget.as_ref().parent();
    while let Some(widget) = current {
        if widget.has_css_class(PANEL_CLASS) {
            return Some(widget);
        }
        current = widget.parent();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::level_words;

    #[test]
    fn levels_said_in_words() {
        assert_eq!(level_words(0.0), "Normal");
        assert_eq!(level_words(0.4), "Normal");
        assert_eq!(level_words(10.0), "A little more");
        assert_eq!(level_words(35.0), "More");
        assert_eq!(level_words(100.0), "Much more");
        assert_eq!(level_words(-25.0), "A little less");
        assert_eq!(level_words(-60.0), "Less");
        assert_eq!(level_words(-61.0), "Much less");
    }
}
