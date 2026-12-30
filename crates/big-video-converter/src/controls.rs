//! Controls that show one of the [`Choices`] and change it.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use adw::prelude::*;
use big_gtk_kit::switch::set_active;
use big_media_data::i18n::i18n;
use big_media_widgets::input::slider_keys::page_step;
use big_media_widgets::theme::set_class;
use big_relm4_components::input::dropdown::named_drop_down;
use big_relm4_components::input::switch::named_switch;
use big_relm4_components::layout::didactic_card::{BigDidacticCardSpec, didactic_card};
use gtk::glib;

use crate::choices::Choices;

const ILLUSTRATIONS: &str = "/br/com/biglinux/VideoConverter/illustrations";

/// Something to do to `T`.
#[derive(Clone)]
pub struct ChangeTo<T>(Rc<dyn Fn(&mut T)>);

/// Something to do to the choices.
pub type Change = ChangeTo<Choices>;

impl<T> ChangeTo<T> {
    pub fn new(change: impl Fn(&mut T) + 'static) -> Self {
        Self(Rc::new(change))
    }

    pub fn apply(&self, changed: &mut T) {
        (self.0)(changed);
    }
}

impl<T> fmt::Debug for ChangeTo<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("ChangeTo").finish_non_exhaustive()
    }
}

/// What a control shows of the choices, and how it sets that.
pub struct Bound<T> {
    /// Names the control.
    pub name: String,
    pub get: fn(&Choices) -> T,
    pub set: fn(&mut Choices, T),
}

/// A choice that may also be typed.
pub struct Typed<T> {
    /// What a person would type.
    pub example: String,
    pub parse: fn(&str) -> Option<T>,
    pub write: fn(&T) -> String,
}

/// Brings one control to the choices.
type Show = Box<dyn Fn(&Choices)>;

/// Controls made together. Showing the choices reports each value a control
/// changes to, which is then no change.
pub struct Controls {
    emit: Rc<dyn Fn(Change)>,
    shown: Vec<Show>,
}

impl Controls {
    pub fn new(emit: impl Fn(Change) + 'static) -> Self {
        Self {
            emit: Rc::new(emit),
            shown: Vec::new(),
        }
    }

    /// Bring every control to `choices`.
    pub fn show(&self, choices: &Choices) {
        for show in &self.shown {
            show(choices);
        }
    }

    /// Run `show` with the widget and the choices, while the widget lives.
    pub fn follow<Widget: IsA<gtk::Widget>>(
        &mut self,
        widget: &Widget,
        show: impl Fn(&Widget, &Choices) + 'static,
    ) {
        let widget = widget.downgrade();
        self.shown.push(Box::new(move |choices| {
            if let Some(widget) = widget.upgrade() {
                show(&widget, choices);
            }
        }));
    }

    /// Let `widget` be used while `applies`.
    pub fn enable(&mut self, widget: &impl IsA<gtk::Widget>, applies: fn(&Choices) -> bool) {
        self.follow(widget.as_ref(), move |widget, choices| {
            widget.set_sensitive(applies(choices));
        });
    }

    pub fn switch(&mut self, bound: Bound<bool>) -> gtk::Switch {
        let Bound { name, get, set } = bound;
        let switch = named_switch(false, &name);
        let emit = Rc::clone(&self.emit);
        switch.connect_active_notify(move |switch| {
            let is_on = switch.is_active();
            emit(Change::new(move |choices| set(choices, is_on)));
        });
        self.follow(&switch, move |switch, choices| {
            set_active(switch, get(choices));
        });
        switch
    }

    /// One of `offered`, each with its name.
    pub fn choice<T: Clone + PartialEq + 'static>(
        &mut self,
        bound: Bound<T>,
        offered: Vec<(T, String)>,
    ) -> gtk::DropDown {
        let Bound { name, get, set } = bound;
        let (values, names): (Vec<_>, Vec<_>) = offered.into_iter().unzip();
        let drop_down = named(&name, &names);
        let places = values.clone();
        let emit = Rc::clone(&self.emit);
        drop_down.connect_selected_notify(move |drop_down| {
            if let Some(value) = values.get(drop_down.selected() as usize).cloned() {
                emit(Change::new(move |choices| set(choices, value.clone())));
            }
        });
        self.follow(&drop_down, move |drop_down, choices| {
            let value = get(choices);
            let place = (0..).zip(&places).find(|(_, other)| **other == value);
            drop_down.set_selected(place.map_or(gtk::INVALID_LIST_POSITION, |(place, _)| place));
        });
        drop_down
    }

    /// One of `offered` or, last in the list, what is typed in the field, which
    /// shows only then.
    pub fn choice_or_typed<T: Clone + PartialEq + 'static>(
        &mut self,
        bound: Bound<T>,
        offered: Vec<(T, String)>,
        typed: Typed<T>,
    ) -> (gtk::DropDown, gtk::Entry) {
        let Bound { name, get, set } = bound;
        let Typed {
            example,
            parse,
            write,
        } = typed;
        let (values, mut names): (Vec<_>, Vec<_>) = offered.into_iter().unzip();
        names.push(i18n("Custom"));
        let drop_down = named(&name, &names);
        let entry = gtk::Entry::builder()
            .placeholder_text(example)
            .visible(false)
            .build();
        entry.update_property(&[gtk::accessible::Property::Label(&name)]);
        let typed_place = u32::try_from(values.len()).unwrap_or(gtk::INVALID_LIST_POSITION);

        let places = values.clone();
        let emit = Rc::clone(&self.emit);
        let field = entry.downgrade();
        drop_down.connect_selected_notify(move |drop_down| {
            let place = drop_down.selected();
            if let Some(entry) = field.upgrade() {
                entry.set_visible(place == typed_place);
            }
            if let Some(value) = values.get(place as usize).cloned() {
                emit(Change::new(move |choices| set(choices, value.clone())));
            }
        });
        let emit = Rc::clone(&self.emit);
        entry.connect_changed(move |entry| {
            let value = parse(&entry.text());
            set_class(entry, "error", value.is_none() && !entry.text().is_empty());
            if let Some(value) = value {
                emit(Change::new(move |choices| set(choices, value.clone())));
            }
        });
        let field = entry.downgrade();
        let known = RefCell::new(None);
        self.follow(&drop_down, move |drop_down, choices| {
            let Some(entry) = field.upgrade() else {
                return;
            };
            let value = get(choices);
            let is_known = known.replace(Some(value.clone())).as_ref() == Some(&value);
            if drop_down.selected() == typed_place
                && parse(&entry.text()).map_or(is_known, |typed| typed == value)
            {
                // It was typed, or something else is about to be.
                return;
            }
            let place = (0..).zip(&places).find(|(_, other)| **other == value);
            if let Some((place, _)) = place {
                drop_down.set_selected(place);
            } else {
                entry.set_text(&write(&value));
                drop_down.set_selected(typed_place);
            }
        });
        (drop_down, entry)
    }

    /// One of `offered`, a row for each with its name and what tells it apart.
    pub fn rows<T: Clone + PartialEq + 'static>(
        &mut self,
        get: fn(&Choices) -> T,
        set: fn(&mut Choices, T),
        offered: Vec<(T, String, String)>,
    ) -> Vec<adw::ActionRow> {
        let mut group: Option<gtk::CheckButton> = None;
        let mut rows = Vec::new();
        for (value, name, detail) in offered {
            let check = gtk::CheckButton::builder()
                .valign(gtk::Align::Center)
                .build();
            check.update_property(&[gtk::accessible::Property::Label(&name)]);
            check.set_group(group.as_ref());
            let row = adw::ActionRow::builder()
                .title(&name)
                .subtitle(&detail)
                .activatable_widget(&check)
                .build();
            row.add_prefix(&check);
            let emit = Rc::clone(&self.emit);
            let taken = value.clone();
            check.connect_toggled(move |check| {
                if check.is_active() {
                    let value = taken.clone();
                    emit(Change::new(move |choices| set(choices, value.clone())));
                }
            });
            self.follow(&check, move |check, choices| {
                if get(choices) == value {
                    check.set_active(true);
                }
            });
            rows.push(row);
            group = Some(check);
        }
        rows
    }

    /// The number in `spin`.
    pub fn number(
        &mut self,
        spin: &gtk::SpinButton,
        get: fn(&Choices) -> f64,
        set: fn(&mut Choices, f64),
    ) {
        let emit = Rc::clone(&self.emit);
        spin.connect_value_changed(move |spin| {
            let value = spin.value();
            emit(Change::new(move |choices| set(choices, value)));
        });
        self.follow(spin, move |spin, choices| spin.set_value(get(choices)));
    }

    /// A slider within `range` whose value `tell` puts in words, after its name.
    pub fn slider(
        &mut self,
        bound: Bound<f64>,
        range: std::ops::RangeInclusive<f64>,
        step: f64,
        tell: fn(f64) -> String,
    ) -> gtk::Box {
        let Bound { name, get, set } = bound;
        let scale = big_gtk_kit::slider::with_range(
            gtk::Orientation::Horizontal,
            *range.start(),
            *range.end(),
            step,
        );
        let page = page_step(*range.start(), *range.end(), step);
        scale.adjustment().set_page_increment(page);
        scale.set_draw_value(false);
        scale.set_hexpand(true);
        scale.update_property(&[gtk::accessible::Property::Label(&name)]);
        let label = gtk::Label::new(Some(&name));
        // As wide for every value, so the slider keeps its length.
        let value = gtk::Label::builder()
            .width_chars(7)
            .xalign(1.0)
            .css_classes(["numeric"])
            .build();
        let emit = Rc::clone(&self.emit);
        let told = value.downgrade();
        scale.connect_value_changed(move |scale| {
            let value = scale.value();
            let text = tell(value);
            scale.update_property(&[gtk::accessible::Property::ValueText(&text)]);
            if let Some(told) = told.upgrade() {
                told.set_label(&text);
            }
            emit(Change::new(move |choices| set(choices, value)));
        });
        let text = tell(scale.value());
        scale.update_property(&[gtk::accessible::Property::ValueText(&text)]);
        value.set_label(&text);
        self.follow(&scale, move |scale, choices| scale.set_value(get(choices)));
        line(&[label.upcast_ref(), scale.upcast_ref(), value.upcast_ref()])
    }
}

fn named(name: &str, choices: &[String]) -> gtk::DropDown {
    let choices: Vec<_> = choices.iter().map(String::as_str).collect();
    let model = gtk::StringList::new(&choices);
    named_drop_down(gtk::DropDown::builder().model(&model), name)
}

/// `parts` beside each other.
pub fn line(parts: &[&gtk::Widget]) -> gtk::Box {
    let line = gtk::Box::builder().spacing(12).build();
    for part in parts {
        line.append(*part);
    }
    line
}

/// `name`, then `control` at the end of the line.
pub fn named_line(name: &str, control: &impl IsA<gtk::Widget>) -> gtk::Box {
    let label = gtk::Label::builder()
        .label(name)
        .xalign(0.0)
        .wrap(true)
        .hexpand(true)
        .build();
    control.set_valign(gtk::Align::Center);
    line(&[label.upcast_ref(), control.upcast_ref()])
}

/// `parts` under each other.
pub fn column(parts: &[&gtk::Widget]) -> gtk::Box {
    let column = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .valign(gtk::Align::Center)
        .build();
    for part in parts {
        column.append(*part);
    }
    column
}

/// A setting with its `picture`, its name, what it does and its `control`.
pub fn explained(
    picture: &str,
    title: &str,
    text: &str,
    control: &impl IsA<gtk::Widget>,
) -> gtk::Box {
    let spec = BigDidacticCardSpec::new(ILLUSTRATIONS, picture, title, text);
    didactic_card(spec, control)
}

/// [`explained`] with its `control` across the card, under the rest.
pub fn explained_wide(
    picture: &str,
    title: &str,
    text: &str,
    control: &impl IsA<gtk::Widget>,
) -> gtk::Box {
    let spec = BigDidacticCardSpec::new(ILLUSTRATIONS, picture, title, text);
    didactic_card(spec.full_width(), control)
}

/// [`explained`] with a switch, and `more` under it while that is on.
pub fn explained_switch(
    picture: &str,
    title: &str,
    text: &str,
    switch: &gtk::Switch,
    more: &[&gtk::Widget],
) -> gtk::Box {
    let head = explained(picture, title, text, switch);
    // The card is what holds both.
    head.remove_css_class("didactic-card");
    let below = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(12)
        .build();
    for part in more {
        below.append(*part);
    }
    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["didactic-card"])
        .build();
    card.append(&head);
    card.append(&below);
    switch
        .bind_property("active", &below, "visible")
        .flags(glib::BindingFlags::SYNC_CREATE)
        .build();
    card
}
