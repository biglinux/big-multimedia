//! The names of the bar's buttons: a [`ButtonFace`] draws a button's icon with
//! its name under or beside it, and a [`ButtonRow`] gives every face the width
//! its name needs or, where one would not fit, only the icon's to all of them.
//! The widths come from GTK's own measuring, so language, font and theme count.

use std::cell::{Cell, OnceCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{Orientation, glib};

use crate::settings::{Settings, keys};

/// Between the icon and its name.
const UNDER_GAP: i32 = 2;
const BESIDE_GAP: i32 = 6;
/// The least width of a face with its name under the icon, so short names
/// make buttons as easy to hit as long ones.
const UNDER_WIDTH: i32 = 44;
/// Between the row's zones.
const ZONE_GAP: i32 = 12;

/// Where the bar writes its buttons' names.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum NamePlace {
    Under,
    Beside,
    #[default]
    Nowhere,
}

impl NamePlace {
    /// The values of `ui-bar-names`, in the order Preferences lists them.
    pub(crate) const VALUES: &[&str] = &["under", "beside", "icons"];

    pub(crate) fn of(settings: &Settings) -> Self {
        match settings.get_string(keys::UI_BAR_NAMES).as_str() {
            "beside" => Self::Beside,
            "icons" => Self::Nowhere,
            _ => Self::Under,
        }
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct ButtonFace {
        pub(super) icon: gtk::Image,
        pub(super) name: gtk::Label,
        pub(super) place: Cell<NamePlace>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ButtonFace {
        const NAME: &'static str = "BigVideoButtonFace";
        type Type = super::ButtonFace;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("buttonface");
            klass.set_accessible_role(gtk::AccessibleRole::Presentation);
        }
    }

    impl ObjectImpl for ButtonFace {
        fn constructed(&self) {
            self.parent_constructed();
            self.icon.set_parent(&*self.obj());
            self.name.set_parent(&*self.obj());
            self.name.add_css_class("osd-value-label");
        }

        fn dispose(&self) {
            self.icon.unparent();
            self.name.unparent();
        }
    }

    impl ButtonFace {
        /// The width of the icon, and of the icon with the name. The second is
        /// always the wider, so a face knows from its width alone which it got.
        fn widths(&self) -> (i32, i32) {
            let icon = self.icon.measure(Orientation::Horizontal, -1).1;
            let name = self.name.measure(Orientation::Horizontal, -1).1;
            let named = match self.place.get() {
                NamePlace::Under => name.max(UNDER_WIDTH).max(icon + 1),
                NamePlace::Beside => icon + BESIDE_GAP + name,
                NamePlace::Nowhere => icon,
            };
            (icon, named)
        }

        fn shows_name(&self, width: i32) -> bool {
            self.place.get() != NamePlace::Nowhere && width >= self.widths().1
        }
    }

    impl WidgetImpl for ButtonFace {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            if orientation == Orientation::Horizontal {
                let (icon, named) = self.widths();
                return (icon, named, -1, -1);
            }
            let icon = self.icon.measure(Orientation::Vertical, -1).1;
            let height = if for_size < 0 || self.shows_name(for_size) {
                let name = self.name.measure(Orientation::Vertical, -1).1;
                match self.place.get() {
                    NamePlace::Under => icon + UNDER_GAP + name,
                    NamePlace::Beside => icon.max(name),
                    NamePlace::Nowhere => icon,
                }
            } else {
                icon
            };
            (icon.min(height), height, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let named = self.shows_name(width);
            self.name.set_child_visible(named);
            let place = |widget: &gtk::Widget, x: i32, y: i32, width: i32, height: i32| {
                widget.size_allocate(&gtk::Allocation::new(x, y, width, height), -1);
            };
            let (icon, name) = (self.icon.upcast_ref(), self.name.upcast_ref());
            if !named {
                place(icon, 0, 0, width, height);
                return;
            }
            let (_, name_height, ..) = self.name.measure(Orientation::Vertical, -1);
            if self.place.get() == NamePlace::Under {
                // From the bottom up, so names line up under icons of any size.
                let name_y = height - name_height;
                place(icon, 0, 0, width, (name_y - UNDER_GAP).max(0));
                place(name, 0, name_y, width, name_height);
                return;
            }
            let (icon_width, needed) = self.widths();
            let start = (width - needed) / 2;
            let name_width = needed - icon_width - BESIDE_GAP;
            let name_x = start + icon_width + BESIDE_GAP;
            let (icon_x, name_x) = if self.obj().direction() == gtk::TextDirection::Rtl {
                (width - start - icon_width, width - name_x - name_width)
            } else {
                (start, name_x)
            };
            place(icon, icon_x, 0, icon_width, height);
            place(
                name,
                name_x,
                (height - name_height) / 2,
                name_width,
                name_height,
            );
        }
    }

    #[derive(Default)]
    pub struct ButtonRow {
        pub(super) zones: OnceCell<[gtk::Box; 3]>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ButtonRow {
        const NAME: &'static str = "BigVideoButtonRow";
        type Type = super::ButtonRow;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("buttonrow");
            klass.set_accessible_role(gtk::AccessibleRole::Presentation);
        }
    }

    impl ObjectImpl for ButtonRow {
        fn dispose(&self) {
            for zone in self.zones() {
                zone.unparent();
            }
        }
    }

    impl ButtonRow {
        fn zones(&self) -> &[gtk::Box] {
            self.zones.get().map_or(&[], |zones| zones.as_slice())
        }

        /// Each zone's width with names and without them.
        fn widths(&self) -> (Vec<i32>, Vec<i32>) {
            self.zones()
                .iter()
                .map(|zone| {
                    let (icons, named, ..) = zone.measure(Orientation::Horizontal, -1);
                    (named, icons)
                })
                .unzip()
        }

        /// The height of the tallest zone, each as wide as `widths` says.
        fn height_of(&self, widths: &[i32]) -> i32 {
            self.zones()
                .iter()
                .zip(widths)
                .map(|(zone, width)| zone.measure(Orientation::Vertical, *width).1)
                .max()
                .unwrap_or(0)
        }

        /// The zones' widths in a row `width` wide: all with names, or none.
        fn widths_in(&self, width: i32) -> Vec<i32> {
            let (named, icons) = self.widths();
            if width < 0 || total(&named) <= width {
                named
            } else {
                icons
            }
        }
    }

    fn total(widths: &[i32]) -> i32 {
        widths.iter().sum::<i32>() + 2 * ZONE_GAP
    }

    impl WidgetImpl for ButtonRow {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            if orientation == Orientation::Horizontal {
                let (named, icons) = self.widths();
                return (total(&icons), total(&named), -1, -1);
            }
            let height = self.height_of(&self.widths_in(for_size));
            (height, height, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let widths = self.widths_in(width);
            let (Some([start, center, end]), &[start_width, center_width, end_width]) =
                (self.zones.get(), widths.as_slice())
            else {
                return;
            };
            // The bar may keep the names' height while none shows.
            let row_height = self.height_of(&widths).min(height);
            let y = (height - row_height) / 2;
            // In the middle of the window, unless a side needs the room.
            let end_x = width - end_width;
            let center_x = ((width - center_width) / 2)
                .min(end_x - ZONE_GAP - center_width)
                .max(start_width + ZONE_GAP);
            let mirrored = self.obj().direction() == gtk::TextDirection::Rtl;
            for (zone, x, zone_width) in [
                (start, 0, start_width),
                (center, center_x, center_width),
                (end, end_x, end_width),
            ] {
                let x = if mirrored { width - x - zone_width } else { x };
                zone.size_allocate(&gtk::Allocation::new(x, y, zone_width, row_height), -1);
            }
        }
    }
}

glib::wrapper! {
    /// A button's icon and its name, which shows where the face has the width
    /// for it.
    pub struct ButtonFace(ObjectSubclass<imp::ButtonFace>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ButtonFace {
    /// Give `button` a face; its accessible name and tooltip stay.
    pub(crate) fn put_on(button: &impl IsA<gtk::Button>, icon: &str, name: &str) -> Self {
        let face: Self = glib::Object::new();
        face.set_icon(icon);
        face.set_name(name);
        button.as_ref().set_child(Some(&face));
        face
    }

    pub(crate) fn set_icon(&self, icon: &str) {
        self.imp().icon.set_icon_name(Some(icon));
    }

    pub(crate) fn set_name(&self, name: &str) {
        self.imp().name.set_label(name);
    }

    /// The label the name is written in.
    pub(crate) fn name_label(&self) -> &gtk::Label {
        &self.imp().name
    }

    #[cfg(test)]
    pub(crate) fn name_place(&self) -> NamePlace {
        self.imp().place.get()
    }

    pub(crate) fn set_name_place(&self, place: NamePlace) {
        if self.imp().place.replace(place) == place {
            return;
        }
        // As tall as the bar, so the names of all buttons share one line.
        if let Some(button) = self.parent() {
            button.set_valign(if place == NamePlace::Nowhere {
                gtk::Align::Center
            } else {
                gtk::Align::Fill
            });
        }
        // A name held at its widest text starts right after the icon.
        let align = if place == NamePlace::Beside { 0.0 } else { 0.5 };
        self.name_label().set_xalign(align);
        self.queue_resize();
    }
}

glib::wrapper! {
    /// The bar's start, center and end zones, with every button's name or none.
    pub struct ButtonRow(ObjectSubclass<imp::ButtonRow>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ButtonRow {
    pub(crate) fn new(zones: [gtk::Box; 3]) -> Self {
        let row: Self = glib::Object::new();
        for zone in &zones {
            zone.set_parent(&row);
        }
        let _ = row.imp().zones.set(zones);
        row
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn faces(names: &[&str], place: NamePlace) -> (gtk::Box, Vec<ButtonFace>) {
        let zone = gtk::Box::new(Orientation::Horizontal, 2);
        let faces = names
            .iter()
            .map(|name| {
                let button = gtk::Button::new();
                let face = ButtonFace::put_on(&button, "edit-cut-symbolic", name);
                face.set_name_place(place);
                zone.append(&button);
                face
            })
            .collect();
        (zone, faces)
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn every_name_shows_or_none_does() {
        gtk::init().unwrap();
        for place in [NamePlace::Under, NamePlace::Beside] {
            let mut all = Vec::new();
            let zones = [
                &["Volume", "Voice"][..],
                &["Play"],
                &["A much longer name", "Cut"],
            ]
            .map(|names| {
                let (zone, faces) = faces(names, place);
                all.extend(faces);
                zone
            });
            let row = ButtonRow::new(zones);
            let window = gtk::Window::builder().child(&row).build();
            window.present();
            let shown = |width: i32| {
                let height = row.measure(Orientation::Vertical, width).1;
                row.allocate(width, height, -1, None);
                let shown = all
                    .iter()
                    .filter(|face| face.name_label().is_child_visible());
                (shown.count(), height)
            };
            let (icons, named, ..) = row.measure(Orientation::Horizontal, -1);
            assert!(icons < named);
            let (count, tall) = shown(named);
            assert_eq!(count, all.len());
            let (count, short) = shown(named - 1);
            assert_eq!(count, 0, "one name does not fit, so none shows");
            assert!(short <= tall);
            assert_eq!(shown(icons).0, 0);

            // A longer text asks for more, as a translation or bigger font does.
            all[0].set_name("A name that needs more room");
            assert_eq!(shown(named).0, 0);

            row.set_direction(gtk::TextDirection::Rtl);
            row.allocate(named, tall, -1, None);
            let [start, _, end] = row.imp().zones.get().unwrap();
            let x = |zone: &gtk::Box| zone.compute_bounds(&row).unwrap().x();
            assert!(x(start) > x(end));
            window.destroy();
        }
    }
}
