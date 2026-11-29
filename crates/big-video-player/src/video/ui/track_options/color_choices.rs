//! A row of color swatches to pick one from, the last opening the color
//! dialog for any other.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::gdk::prelude::GdkCairoContextExt;
use gtk::prelude::*;
use gtk::{gdk, glib};

use crate::i18n::i18n;
use big_media_components::mpv_color::{mpv_to_rgba, rgba_to_mpv};
use big_media_widgets::input::radio_group::make_radio_group;

/// A swatch: its color in mpv's form and its name (a msgid).
pub(super) type Swatch = (&'static str, &'static str);

const SWATCH_SIZE: i32 = 28;

pub(super) struct ColorChoices {
    pub root: gtk::Box,
    inner: Rc<Inner>,
}

struct Inner {
    swatches: Vec<(glib::WeakRef<gtk::ToggleButton>, &'static str)>,
    other: glib::WeakRef<gtk::ToggleButton>,
    /// The color shown on the last swatch while none of the others matches.
    other_color: Rc<Cell<Option<gdk::RGBA>>>,
    current: RefCell<String>,
    /// Set while showing a color from elsewhere, so it is not picked again.
    quiet: Cell<bool>,
    pick: Box<dyn Fn(String)>,
}

impl ColorChoices {
    /// Swatches named `label` for a screen reader; `pick` gets each color the
    /// person chooses, in mpv's form.
    pub(super) fn new(label: &str, swatches: &[Swatch], pick: impl Fn(String) + 'static) -> Self {
        let root = gtk::Box::builder()
            .spacing(8)
            .valign(gtk::Align::Center)
            .accessible_role(gtk::AccessibleRole::Group)
            .build();
        root.update_property(&[gtk::accessible::Property::Label(label)]);
        let mut buttons = Vec::with_capacity(swatches.len());
        let mut radios = Vec::with_capacity(swatches.len());
        let mut first: Option<gtk::ToggleButton> = None;
        for (color, name) in swatches {
            let rgba = mpv_to_rgba(color);
            let button = swatch_button(&i18n(name), gtk::AccessibleRole::Radio, move || Some(rgba));
            button.set_group(first.as_ref());
            first.get_or_insert_with(|| button.clone());
            root.append(&button);
            buttons.push((button.downgrade(), *color));
            radios.push(button);
        }
        // "Other Color…" opens a dialog, so the arrows leave it out: it is
        // a Tab stop of its own.
        make_radio_group(&radios);
        let other_color = Rc::new(Cell::new(None));
        let other = swatch_button(&i18n("Other Color…"), gtk::AccessibleRole::ToggleButton, {
            let other_color = Rc::clone(&other_color);
            move || other_color.get()
        });
        other.set_group(first.as_ref());
        root.append(&other);

        let inner = Rc::new(Inner {
            swatches: buttons,
            other: other.downgrade(),
            other_color,
            current: RefCell::default(),
            quiet: Cell::new(false),
            pick: Box::new(pick),
        });
        for (button, color) in &inner.swatches {
            let Some(button) = button.upgrade() else {
                continue;
            };
            let inner = Rc::clone(&inner);
            let color = *color;
            button.connect_toggled(move |button| {
                if button.is_active() && !inner.quiet.get() {
                    inner.current.replace(color.to_owned());
                    (inner.pick)(color.to_owned());
                }
            });
        }
        other.connect_clicked({
            let inner = Rc::clone(&inner);
            move |button| choose_other(button, &inner)
        });
        Self { root, inner }
    }

    /// Mark `color` as the chosen one, without calling back.
    pub(super) fn show(&self, color: &str) {
        show(&self.inner, color);
    }
}

fn show(inner: &Inner, color: &str) {
    inner.quiet.set(true);
    inner.current.replace(color.to_owned());
    let known = inner
        .swatches
        .iter()
        .find(|(_, swatch)| swatch.eq_ignore_ascii_case(color))
        .and_then(|(button, _)| button.upgrade());
    let other = inner.other.upgrade();
    if let Some(button) = known {
        inner.other_color.set(None);
        button.set_active(true);
    } else {
        inner.other_color.set(Some(mpv_to_rgba(color)));
        if let Some(other) = &other {
            other.set_active(true);
        }
    }
    if let Some(other) = other {
        other.queue_draw();
        if let Some(swatch) = other.child() {
            swatch.queue_draw();
        }
    }
    inner.quiet.set(false);
}

/// The color dialog, opened from the last swatch; cancelling it leaves the
/// earlier choice marked.
fn choose_other(button: &gtk::ToggleButton, inner: &Rc<Inner>) {
    let window = button.root().and_downcast::<gtk::Window>();
    let dialog = gtk::ColorDialog::builder().with_alpha(true).build();
    let initial = mpv_to_rgba(&inner.current.borrow());
    let inner = Rc::clone(inner);
    dialog.choose_rgba(
        window.as_ref(),
        Some(&initial),
        gtk::gio::Cancellable::NONE,
        move |answer| {
            let current = inner.current.borrow().clone();
            match answer {
                Ok(rgba) => {
                    let color = rgba_to_mpv(rgba);
                    show(&inner, &color);
                    (inner.pick)(color);
                }
                Err(_) => show(&inner, &current),
            }
        },
    );
}

/// A round toggle filled with `color` (none draws a plus), checked when on.
fn swatch_button(
    name: &str,
    role: gtk::AccessibleRole,
    color: impl Fn() -> Option<gdk::RGBA> + 'static,
) -> gtk::ToggleButton {
    let area = gtk::DrawingArea::builder()
        .content_width(SWATCH_SIZE)
        .content_height(SWATCH_SIZE)
        .build();
    let button = gtk::ToggleButton::builder()
        .child(&area)
        .css_classes(["swatch-choice"])
        .accessible_role(role)
        .build();
    big_gtk_kit::tooltip::name_control(&button, name);
    area.set_draw_func(move |area, cairo, width, height| {
        let on = area
            .parent()
            .and_downcast::<gtk::ToggleButton>()
            .is_some_and(|button| button.is_active());
        draw_swatch(
            cairo,
            f64::from(width),
            f64::from(height),
            color(),
            on,
            area.color(),
        );
    });
    button.connect_toggled(|button| {
        if let Some(area) = button.child() {
            area.queue_draw();
        }
    });
    button
}

fn draw_swatch(
    cairo: &gtk::cairo::Context,
    width: f64,
    height: f64,
    color: Option<gdk::RGBA>,
    on: bool,
    foreground: gdk::RGBA,
) {
    let (x, y, radius) = (width / 2.0, height / 2.0, width.min(height) / 2.0 - 1.0);
    cairo.arc(x, y, radius, 0.0, std::f64::consts::TAU);
    if let Some(color) = color {
        cairo.set_source_color(&color);
        let _ = cairo.fill_preserve();
    }
    // A filled swatch's rim takes the tone opposite its fill, so a dark one
    // on a dark card (Graphite) never reads as the empty "Other Color…".
    let (rim, rim_width, rim_alpha) = match color {
        Some(color) => (mark_color(color), 1.5, 0.6),
        None => (foreground, 1.0, 0.3),
    };
    cairo.set_line_width(rim_width);
    cairo.set_source_color(&gdk::RGBA::new(
        rim.red(),
        rim.green(),
        rim.blue(),
        rim_alpha,
    ));
    let _ = cairo.stroke();
    let mark = match color {
        None => {
            // The plus of "Other Color…".
            cairo.move_to(x - radius * 0.4, y);
            cairo.line_to(x + radius * 0.4, y);
            cairo.move_to(x, y - radius * 0.4);
            cairo.line_to(x, y + radius * 0.4);
            foreground
        }
        Some(color) if on => {
            cairo.move_to(x - radius * 0.4, y);
            cairo.line_to(x - radius * 0.1, y + radius * 0.3);
            cairo.line_to(x + radius * 0.45, y - radius * 0.3);
            mark_color(color)
        }
        Some(_) => return,
    };
    cairo.set_line_width(2.0);
    cairo.set_line_cap(gtk::cairo::LineCap::Round);
    cairo.set_line_join(gtk::cairo::LineJoin::Round);
    cairo.set_source_color(&gdk::RGBA::new(mark.red(), mark.green(), mark.blue(), 1.0));
    let _ = cairo.stroke();
}

/// Black on a light swatch, white on a dark or see-through one.
fn mark_color(swatch: gdk::RGBA) -> gdk::RGBA {
    let luminance = 0.2126 * swatch.red() + 0.7152 * swatch.green() + 0.0722 * swatch.blue();
    if swatch.alpha() > 0.5 && luminance > 0.5 {
        gdk::RGBA::BLACK
    } else {
        gdk::RGBA::WHITE
    }
}

#[cfg(test)]
mod tests {
    use super::mark_color;
    use gtk::gdk;

    #[test]
    fn check_mark_contrasts_with_swatch() {
        assert_eq!(mark_color(gdk::RGBA::WHITE), gdk::RGBA::BLACK);
        assert_eq!(
            mark_color(gdk::RGBA::new(1.0, 0.88, 0.3, 1.0)),
            gdk::RGBA::BLACK
        );
        assert_eq!(mark_color(gdk::RGBA::BLACK), gdk::RGBA::WHITE);
        assert_eq!(
            mark_color(gdk::RGBA::new(1.0, 1.0, 1.0, 0.3)),
            gdk::RGBA::WHITE
        );
    }
}
