//! The marked parts as numbers, for the keyboard and for exact times.

// kept: the players' dialog edits one cut, whose place in the list means
// nothing; here all parts are edited together and their order is a choice.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use big_gtk_kit::dialog::Dialog;
use big_gtk_kit::dialog_page::BigDialogPage;
use big_gtk_kit::tooltip::icon_button;
use big_media_components::preference_rows::playback_time_row;
use big_media_convert::Cut;
use big_media_data::i18n::i18n;
use gtk::glib;

/// What the rows show of a second.
const SHOWN_PARTS: f64 = 100.0;
/// The shortest stretch the rows can show, in seconds.
const SHOWN: f64 = 1.0 / SHOWN_PARTS;

/// A part being edited.
struct Fields {
    group: adw::PreferencesGroup,
    start: gtk::SpinButton,
    stop: gtk::SpinButton,
    up: gtk::Button,
    down: gtk::Button,
    /// The times as they came, finer than what shows.
    exact: Cut,
}

/// The number `row` shows, or `exact` where it shows just that.
fn seconds_of(row: &gtk::SpinButton, exact: f64) -> f64 {
    if (row.value() * SHOWN_PARTS).round() == (exact * SHOWN_PARTS).round() {
        exact
    } else {
        row.value()
    }
}

impl Fields {
    fn cut(&self) -> Cut {
        Cut {
            start: seconds_of(&self.start, self.exact.start),
            stop: seconds_of(&self.stop, self.exact.stop),
        }
    }
}

struct Editor {
    seconds: f64,
    is_ordered: bool,
    parts: RefCell<Vec<Fields>>,
    list: gtk::Box,
    problem: gtk::Label,
    add: gtk::Button,
    clear: gtk::Button,
}

/// What is edited: the sound `seconds` long, heard at `position`, and its
/// parts.
pub struct Edited<'a> {
    /// The file's.
    pub name: &'a str,
    /// Length of the sound.
    pub seconds: f64,
    /// Where a new part begins.
    pub position: f64,
    /// In the order they were marked.
    pub cuts: &'a [Cut],
    /// The parts are used in their order, which can be changed.
    pub is_ordered: bool,
}

/// Show the editor over `parent`. `listen` gets a second to listen from, and
/// `apply` the parts once the person is done.
pub fn present(
    parent: &impl IsA<gtk::Widget>,
    edited: &Edited<'_>,
    listen: impl Fn(f64) + 'static,
    apply: impl Fn(Vec<Cut>) + 'static,
) {
    let page = BigDialogPage::scrolled_clamped(560, 480);
    page.append_description(&i18n(
        "Set when each segment starts and ends. Changes are applied only when you press Apply.",
    ));
    let (position_row, position) =
        playback_time_row(i18n("Position"), edited.position, edited.seconds).into_parts();
    let seek = gtk::Button::builder()
        .label(i18n("Seek"))
        .valign(gtk::Align::Center)
        .build();
    seek.connect_clicked({
        let position = position.downgrade();
        move |_| {
            if let Some(position) = position.upgrade() {
                position.update();
                listen(position.value());
            }
        }
    });
    position_row.add_suffix(&seek);
    let heard = adw::PreferencesGroup::builder()
        .title(glib::markup_escape_text(edited.name))
        .margin_bottom(12)
        .build();
    heard.add(&position_row);
    let problem = gtk::Label::builder()
        .wrap(true)
        .xalign(0.0)
        .visible(false)
        .css_classes(["error"])
        .build();
    let list = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .build();
    let add = gtk::Button::builder().label(i18n("Add Segment")).build();
    let clear = gtk::Button::builder()
        .label(i18n("Delete All"))
        .css_classes(["destructive-action"])
        .sensitive(false)
        .build();
    let acting = gtk::Box::builder().spacing(8).margin_top(12).build();
    acting.append(&add);
    acting.append(&clear);
    for part in [
        heard.upcast_ref::<gtk::Widget>(),
        list.upcast_ref(),
        acting.upcast_ref(),
        problem.upcast_ref(),
    ] {
        page.content().append(part);
    }

    let editor = Rc::new(Editor {
        seconds: edited.seconds,
        is_ordered: edited.is_ordered,
        parts: RefCell::default(),
        list,
        problem,
        add,
        clear,
    });
    for cut in edited.cuts {
        editor.append(*cut);
    }
    editor.add.connect_clicked({
        let editor = Rc::downgrade(&editor);
        let position = position.downgrade();
        move |_| {
            if let (Some(editor), Some(position)) = (editor.upgrade(), position.upgrade()) {
                position.update();
                editor.append(editor.free_from(position.value()));
                if let Some(fields) = editor.parts.borrow().last() {
                    fields.start.grab_focus();
                }
            }
        }
    });
    editor.clear.connect_clicked({
        let editor = Rc::downgrade(&editor);
        move |_| {
            if let Some(editor) = editor.upgrade() {
                for fields in editor.parts.take() {
                    editor.list.remove(&fields.group);
                }
                editor.add.grab_focus();
                editor.number();
            }
        }
    });

    let cancel = gtk::Button::builder().label(i18n("Cancel")).build();
    let done = gtk::Button::builder()
        .label(i18n("Apply"))
        .css_classes(["suggested-action"])
        .build();
    let header = page.header();
    header.set_show_start_title_buttons(false);
    header.set_show_end_title_buttons(false);
    header.pack_start(&cancel);
    header.pack_end(&done);
    let dialog = Dialog::builder(Some(parent))
        .title(i18n("Edit Segments"))
        .content_width(560)
        .content_height(560)
        .child(&page.into_root())
        .build();
    cancel.connect_clicked({
        let dialog = dialog.downgrade();
        move |_| {
            if let Some(dialog) = dialog.upgrade() {
                dialog.close();
            }
        }
    });
    done.connect_clicked({
        let dialog = dialog.downgrade();
        move |_| {
            // The editor lives as long as this button.
            if let Some(cuts) = editor.cuts() {
                apply(cuts);
                if let Some(dialog) = dialog.upgrade() {
                    dialog.close();
                }
            }
        }
    });
    dialog.present();
}

impl Editor {
    fn append(self: &Rc<Self>, cut: Cut) {
        let group = adw::PreferencesGroup::new();
        let (start_row, start) =
            playback_time_row(i18n("Start"), cut.start, self.seconds).into_parts();
        let (stop_row, stop) = playback_time_row(i18n("End"), cut.stop, self.seconds).into_parts();
        group.add(&start_row);
        group.add(&stop_row);
        let suffix = gtk::Box::builder().spacing(6).build();
        let act = |icon: &str, name: String, act: fn(&Self, usize)| {
            let button = icon_button(icon, &name, &["flat"]);
            let editor = Rc::downgrade(self);
            let group = group.downgrade();
            button.connect_clicked(move |_| {
                let (Some(editor), Some(group)) = (editor.upgrade(), group.upgrade()) else {
                    return;
                };
                let of_group = |fields: &Fields| fields.group == group;
                let index = editor.parts.borrow().iter().position(of_group);
                if let Some(index) = index {
                    act(&editor, index);
                    editor.number();
                }
            });
            suffix.append(&button);
            button
        };
        let up = act(
            "go-up-symbolic",
            i18n("Move segment up"),
            |editor, index| {
                editor.swap(index - 1, index, index - 1);
            },
        );
        let down = act(
            "go-down-symbolic",
            i18n("Move segment down"),
            |editor, index| editor.swap(index, index + 1, index + 1),
        );
        act(
            "list-remove-symbolic",
            i18n("Remove segment"),
            |editor, index| {
                let gone = editor.parts.borrow_mut().remove(index);
                editor.list.remove(&gone.group);
                editor.add.grab_focus();
            },
        );
        for button in [&up, &down] {
            button.set_visible(self.is_ordered);
        }
        group.set_header_suffix(Some(&suffix));
        self.list.append(&group);
        self.parts.borrow_mut().push(Fields {
            group,
            start,
            stop,
            up,
            down,
            exact: cut,
        });
        self.number();
    }

    /// Exchange the parts at `first` and `second`, neighbors in this order, and
    /// keep the focus in the one that comes to `focused`.
    fn swap(&self, first: usize, second: usize, focused: usize) {
        let mut parts = self.parts.borrow_mut();
        if second >= parts.len() {
            return;
        }
        parts.swap(first, second);
        let (one, other) = (parts[first].group.clone(), parts[second].group.clone());
        let start = parts[focused].start.clone();
        drop(parts);
        self.list.reorder_child_after(&other, Some(&one));
        start.grab_focus();
    }

    /// The first second, or what there is of one, that is in no part: from
    /// `position` on, or from the beginning. The one at `position` where the
    /// parts have it all.
    fn free_from(&self, position: f64) -> Cut {
        let parts: Vec<_> = self.parts.borrow().iter().map(Fields::cut).collect();
        let latest = (self.seconds - 1.0).max(0.0);
        let position = position.min(latest);
        let free = |mut free: f64| {
            while let Some(taken) =
                (parts.iter()).find(|cut| cut.start < free + SHOWN && free < cut.stop)
            {
                free = taken.stop;
            }
            (free + SHOWN <= self.seconds).then_some(free)
        };
        let Some(free) = free(position).or_else(|| free(0.0)) else {
            return Cut {
                start: position,
                stop: self.seconds.min(position + 1.0),
            };
        };
        let before = parts
            .iter()
            .map(|cut| cut.stop)
            .filter(|&stop| stop <= free);
        let start = before.fold(free.min(latest), f64::max);
        let after = (parts.iter().map(|cut| cut.start)).filter(|&start| start > free);
        Cut {
            start,
            stop: after.fold(self.seconds.min(start + 1.0), f64::min),
        }
    }

    fn number(&self) {
        let parts = self.parts.borrow();
        self.clear.set_sensitive(!parts.is_empty());
        for (fields, number) in parts.iter().zip(1..) {
            let title = i18n("Segment {number}").replace("{number}", &number.to_string());
            fields.group.set_title(&title);
            fields.up.set_sensitive(number > 1);
            fields.down.set_sensitive(number < parts.len());
        }
    }

    /// The parts, or `None` after saying which one is none.
    fn cuts(&self) -> Option<Vec<Cut>> {
        let parts = self.parts.borrow();
        let mut cuts = Vec::with_capacity(parts.len());
        for (fields, number) in parts.iter().zip(1..) {
            // What was typed and not yet entered.
            fields.start.update();
            fields.stop.update();
            let cut = fields.cut();
            if cut.stop <= cut.start {
                let told = i18n("Segment {number} must end after it starts.");
                self.problem
                    .set_label(&told.replace("{number}", &number.to_string()));
                self.problem.set_visible(true);
                fields.stop.grab_focus();
                return None;
            }
            cuts.push(cut);
        }
        Some(cuts)
    }
}

#[cfg(test)]
mod tests {
    use big_gtk_kit::widget_tree::descendants;

    use super::*;

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn parts_are_put_in_order_and_checked_before_they_are_applied() {
        gtk::init().expect("GTK");
        adw::init().expect("libadwaita");
        let window = adw::ApplicationWindow::builder().build();
        window.present();
        // Finer than the hundredths the rows show.
        let first = Cut {
            start: 1.000_04,
            stop: 2.0,
        };
        let second = Cut {
            start: 4.0,
            stop: 5.0,
        };
        let edited = Edited {
            name: "talk.flac",
            seconds: 10.0,
            position: 0.0,
            cuts: &[first, second],
            is_ordered: true,
        };
        let applied = Rc::new(RefCell::new(None));
        present(&window, &edited, |_| {}, {
            let applied = Rc::clone(&applied);
            move |cuts| _ = applied.replace(Some(cuts))
        });
        let dialog = window.visible_dialog().expect("dialog");
        let click = |dialog: &adw::Dialog, name: &str| {
            let named = |button: &gtk::Button| {
                button.label().as_deref() == Some(name)
                    || button.tooltip_text().as_deref() == Some(name)
            };
            descendants(dialog)
                .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
                .find(named)
                .expect("button")
                .emit_clicked();
        };
        let set_last_end = |seconds: f64| {
            descendants(&dialog)
                .filter_map(|widget| widget.downcast::<gtk::SpinButton>().ok())
                .last()
                .expect("row")
                .set_value(seconds);
        };
        let shown: Vec<_> = descendants(&dialog)
            .filter_map(|widget| widget.downcast::<gtk::SpinButton>().ok())
            .map(|spin| spin.text().to_string())
            .collect();
        assert_eq!(
            shown,
            ["0:00.00", "0:01.00", "0:02.00", "0:04.00", "0:05.00"]
        );
        click(&dialog, "Move segment down");
        set_last_end(0.5);
        click(&dialog, "Apply");
        assert!(applied.borrow().is_none());
        set_last_end(2.0);
        click(&dialog, "Apply");
        assert_eq!(applied.take(), Some(vec![second, first]));

        // A new part takes none of what the others have.
        let cut = |(start, stop)| Cut { start, stop };
        for (there, position, added) in [
            (&[][..], 0.0, [(0.0, 1.0), (1.0, 2.0)]),
            (&[(0.0, 8.5)], 0.0, [(8.5, 9.5), (9.5, 10.0)]),
            (&[(1.0, 2.0), (2.5, 3.0)], 1.0, [(2.0, 2.5), (3.0, 4.0)]),
            (&[], 10.0, [(9.0, 10.0), (0.0, 1.0)]),
            (&[(1.0, 9.995)], 5.0, [(0.0, 1.0), (5.0, 6.0)]),
        ] {
            let there: Vec<_> = there.iter().copied().map(cut).collect();
            let edited = Edited {
                position,
                cuts: &there,
                ..edited
            };
            present(&window, &edited, |_| {}, {
                let applied = Rc::clone(&applied);
                move |cuts| _ = applied.replace(Some(cuts))
            });
            let dialog = window.visible_dialog().expect("dialog");
            click(&dialog, "Add Segment");
            click(&dialog, "Add Segment");
            click(&dialog, "Apply");
            let all = there.into_iter().chain(added.map(cut)).collect();
            assert_eq!(applied.take(), Some(all));
        }
    }
}
