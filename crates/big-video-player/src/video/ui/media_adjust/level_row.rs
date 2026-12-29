//! A level set with a slider and shown beside its title, with an undo that
//! shows only away from normal. While its slider moves, the settings panel
//! steps aside so the video shows: every widget but the row goes see-through.

use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use big_media_data::i18n::i18n;
use big_media_widgets::input::slider_keys::page_step;
use gtk::glib;

use crate::video::ui::video_shell::panel_holding;

/// How long the panel stays aside after the slider last moved.
const SETTLE: Duration = Duration::from_millis(900);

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
    /// The level as shown: a number, or words such as "Original size".
    pub value_text: fn(f64) -> String,
}

impl LevelRow {
    pub(crate) fn new(spec: LevelSpec) -> Self {
        let (min, max, step) = spec.range;
        let adjustment = gtk::Adjustment::new(
            spec.initial.clamp(min, max),
            min,
            max,
            step,
            page_step(min, max, step),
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
            .margin_end(12)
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
        root.update_property(&[gtk::accessible::Property::Label(&spec.title)]);

        let (normal, value_text) = (spec.normal, spec.value_text);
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
                let text = value_text(level);
                value.set_label(&text);
                scale.update_property(&[gtk::accessible::Property::ValueText(&text)]);
                let changed = (level - normal).abs() > adjustment.step_increment() / 2.0;
                // A hidden focus would fall to the list, which the panel then
                // scrolls into view: the page jumped after an undo click.
                if !changed && undo.is_focus() {
                    scale.grab_focus();
                }
                undo.set_visible(changed);
            }
        );
        show(&adjustment);
        adjustment.connect_value_changed(show);
        undo.connect_clicked(glib::clone!(
            #[weak]
            adjustment,
            move |_| adjustment.set_value(normal)
        ));
        step_aside_while_moving(&root, &scale);
        Self { root, adjustment }
    }
}

/// The row's first line: title and subtitle, the undo, and the level as shown
/// at the row's end, where it stays whether the undo shows or not.
fn heading_line(spec: &LevelSpec) -> (gtk::Box, gtk::Label, gtk::Button) {
    let titles = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .hexpand(true)
        .valign(gtk::Align::Center)
        .build();
    titles.append(&gtk::Label::builder().label(&spec.title).xalign(0.0).build());
    if let Some(subtitle) = &spec.subtitle {
        titles.append(
            &gtk::Label::builder()
                .label(subtitle)
                .xalign(0.0)
                .wrap(true)
                // The theme's row subtitle, the size every other row's has.
                .css_classes(["subtitle"])
                .build(),
        );
    }
    let value = gtk::Label::builder()
        .css_classes(["dimmed"])
        .valign(gtk::Align::Center)
        .build();
    let undo = big_gtk_kit::tooltip::icon_button(
        "edit-undo-symbolic",
        &i18n("Back to Normal: {setting}").replace("{setting}", &spec.title),
        &["flat", "circular"],
    );
    undo.set_valign(gtk::Align::Center);
    // As tall with the undo as without, so the row does not jump.
    let line = gtk::Box::builder().spacing(8).height_request(34).build();
    line.append(&titles);
    line.append(&undo);
    line.append(&value);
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

/// A level as the whole number it stands at: "-25", "0", "40".
pub(crate) fn whole_number(level: f64) -> String {
    (level.round() as i64).to_string()
}

/// While the person moves `row`'s slider, by pointer or keys, the settings
/// panel shows only that row; it comes back once the slider rests.
fn step_aside_while_moving(row: &gtk::ListBoxRow, scale: &gtk::Scale) {
    // Every step re-arms the timer, so a drag keeps the panel aside while it
    // moves. Press and release are not watched: the slider claims the
    // pointer, and a release never reaches another controller.
    let settle = Rc::new(big_gtk_kit::timer::OnceTimer::new());
    // The slider's own signal for a pointer, wheel or key: a look or a reset
    // sets the adjustment without it.
    scale.connect_change_value(glib::clone!(
        #[weak]
        row,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, _, _| {
            set_aside(&row, true);
            come_back_later(&row, &settle);
            glib::Propagation::Proceed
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
    let Some(card) = row.parent().as_ref().and_then(panel_holding) else {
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

#[cfg(test)]
mod tests {
    use super::whole_number;

    #[test]
    fn levels_shown_as_whole_numbers() {
        for (level, shown) in [(0.0, "0"), (-0.4, "0"), (24.6, "25"), (-100.0, "-100")] {
            assert_eq!(whole_number(level), shown, "{level}");
        }
    }
}
