//! The names of the bar's buttons: a [`ButtonFace`] draws a button's icon with
//! its name under or beside it, a [`PlacesLayout`] gives a zone's buttons even
//! places, and a [`ButtonRow`] gives every face the width its name needs or,
//! where one would not fit, only the icon's to all of them. The widths come from
//! GTK's own measuring, so language, font and theme count.

use std::cell::{Cell, OnceCell, RefCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{Orientation, glib};

use big_media_data::settings::{Settings, keys};

/// Between the icon and its name.
const UNDER_GAP: i32 = 4;
const BESIDE_GAP: i32 = 6;
/// Around a name, so two neighbors never read as one.
const NAME_ROOM: i32 = 8;
/// What a named button's place adds to its icon where the row has the room, so
/// icons stand at even steps whatever their names are.
const PLACE_ROOM: i32 = 32;
/// Between two buttons when one of them has no name, and when no name fits.
const ICON_GAP: i32 = 8;
const TIGHT_GAP: i32 = 4;
/// Between the row's zones.
const ZONE_GAP: i32 = 16;
/// The row's width in full screen, for the seek bar over it: across a whole
/// monitor the pointer would travel too far.
const FULLSCREEN_WIDTH: i32 = 1088;

/// Where a face writes its button's name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum NamePlace {
    Under,
    Beside,
    #[default]
    Nowhere,
}

/// Which names the bar writes, and where (`ui-bar-names`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BarNames {
    Under,
    Beside,
    /// Volume and speed as their levels, and Voice, beside their icons.
    Levels,
    Nowhere,
}

impl BarNames {
    /// The values of `ui-bar-names`, in the order Preferences lists them.
    pub(crate) const VALUES: &[&str] = &["under", "beside", "levels", "icons"];

    pub(crate) fn of(settings: &Settings) -> Self {
        match settings.get_string(keys::UI_BAR_NAMES).as_str() {
            "beside" => Self::Beside,
            "levels" => Self::Levels,
            "icons" => Self::Nowhere,
            _ => Self::Under,
        }
    }

    /// Where the control `id` has its name.
    pub(crate) fn place_of(self, id: &str) -> NamePlace {
        match self {
            Self::Under => NamePlace::Under,
            Self::Beside => NamePlace::Beside,
            Self::Levels if matches!(id, "volume" | "speed" | "voice") => NamePlace::Beside,
            Self::Levels | Self::Nowhere => NamePlace::Nowhere,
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
        pub(super) plain_name: RefCell<String>,
        /// What the control is set to, where it has a level, and whether that
        /// is the normal one.
        pub(super) level: RefCell<Option<(String, bool)>>,
        pub(super) always_level: Cell<bool>,
        /// The widest levels, which the name keeps room for.
        pub(super) levels: Cell<Option<fn() -> Vec<String>>>,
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
            for align in [gtk::Widget::set_halign, gtk::Widget::set_valign] {
                align(self.icon.upcast_ref(), gtk::Align::Center);
            }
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
            let name = self.name_width();
            let named = match self.place() {
                NamePlace::Under => name.max(icon) + NAME_ROOM,
                NamePlace::Beside => icon + BESIDE_GAP + name + NAME_ROOM,
                NamePlace::Nowhere => icon,
            };
            (icon, named)
        }

        fn name_width(&self) -> i32 {
            let written = self.name.measure(Orientation::Horizontal, -1).1;
            let Some(levels) = self.levels.get() else {
                return written;
            };
            let mut texts = levels();
            if !self.always_level.get() {
                texts.push(self.plain_name.borrow().clone());
            }
            texts
                .iter()
                .map(|text| self.name.create_pango_layout(Some(text)).pixel_size().0)
                .fold(written, i32::max)
        }

        /// Where the name goes; nowhere for a face without one.
        fn place(&self) -> NamePlace {
            if self.name.label().is_empty() {
                NamePlace::Nowhere
            } else {
                self.place.get()
            }
        }

        fn shows_name(&self, width: i32) -> bool {
            self.place() != NamePlace::Nowhere && width >= self.widths().1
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
                match self.place() {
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
            let icon: &gtk::Widget = self.icon.upcast_ref();
            let name = self.name.upcast_ref();
            // At the top, whether the name shows or not: icons share one line.
            let icon_height = icon.measure(Orientation::Vertical, -1).1.min(height);
            if !named {
                place(icon, 0, 0, width, icon_height);
                return;
            }
            let (_, name_height, ..) = self.name.measure(Orientation::Vertical, -1);
            if self.place() == NamePlace::Under {
                place(icon, 0, 0, width, icon_height);
                place(name, 0, icon_height + UNDER_GAP, width, name_height);
                return;
            }
            let (icon_width, needed) = self.widths();
            let start = (width - needed) / 2;
            let name_width = needed - icon_width - BESIDE_GAP - NAME_ROOM;
            let name_x = start + icon_width + BESIDE_GAP;
            let (icon_x, name_x) = if self.obj().direction() == gtk::TextDirection::Rtl {
                (width - start - icon_width, width - name_x - name_width)
            } else {
                (start, name_x)
            };
            place(icon, icon_x, 0, icon_width, icon_height);
            place(
                name,
                name_x,
                (icon_height - name_height) / 2,
                name_width,
                name_height,
            );
        }
    }

    #[derive(Default)]
    pub struct PlacesLayout;

    #[glib::object_subclass]
    impl ObjectSubclass for PlacesLayout {
        const NAME: &'static str = "BigVideoPlacesLayout";
        type Type = super::PlacesLayout;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for PlacesLayout {}

    impl LayoutManagerImpl for PlacesLayout {
        fn request_mode(&self, _widget: &gtk::Widget) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(
            &self,
            widget: &gtk::Widget,
            orientation: Orientation,
            for_size: i32,
        ) -> (i32, i32, i32, i32) {
            let places = Places::of(widget);
            if orientation == Orientation::Horizontal {
                return (places.icons(), places.roomy(), -1, -1);
            }
            let width = if for_size < 0 {
                places.roomy()
            } else {
                for_size
            };
            let height = places
                .fitted(width)
                .iter()
                .map(|(child, width, _)| child.measure(Orientation::Vertical, *width).1)
                .max()
                .unwrap_or(0);
            (height, height, -1, -1)
        }

        fn allocate(&self, widget: &gtk::Widget, width: i32, height: i32, _baseline: i32) {
            let mirrored = widget.direction() == gtk::TextDirection::Rtl;
            let mut x = 0;
            for (child, child_width, gap) in Places::of(widget).fitted(width) {
                x += gap;
                let start = if mirrored { width - x - child_width } else { x };
                child.size_allocate(&gtk::Allocation::new(start, 0, child_width, height), -1);
                x += child_width;
            }
        }
    }

    /// The buttons a zone shows, each with the width of its icon and the least
    /// one that shows its name, the same where it has none.
    pub(super) struct Places(Vec<(gtk::Widget, i32, i32)>);

    impl Places {
        pub(super) fn of(zone: &impl IsA<gtk::Widget>) -> Self {
            let places = big_gtk_kit::widget_tree::children(zone.as_ref())
                .filter(WidgetExt::should_layout)
                .map(|child| {
                    let (icon, named, ..) = child.measure(Orientation::Horizontal, -1);
                    (child, icon, named)
                });
            Self(places.collect())
        }

        /// The zone's width with icons alone.
        pub(super) fn icons(&self) -> i32 {
            let gaps = i32::try_from(self.0.len().saturating_sub(1)).unwrap_or(0) * TIGHT_GAP;
            self.0.iter().map(|(_, icon, _)| icon).sum::<i32>() + gaps
        }

        /// The zone's least width with its names.
        pub(super) fn named(&self) -> i32 {
            self.up_to(0)
        }

        /// The zone's width with even places.
        pub(super) fn roomy(&self) -> i32 {
            self.up_to(i32::MAX)
        }

        /// The zone's width with its names and no place grown past `level`.
        fn up_to(&self, level: i32) -> i32 {
            self.named_at(level)
                .map(|(_, width, gap)| width + gap)
                .sum()
        }

        fn named_at(&self, level: i32) -> impl Iterator<Item = (&gtk::Widget, i32, i32)> {
            let mut before = None;
            self.0.iter().map(move |(child, icon, named)| {
                let has_name = named > icon;
                let width = if has_name {
                    level.min(icon + PLACE_ROOM).max(*named)
                } else {
                    *icon
                };
                let gap = match before.replace(has_name) {
                    None => 0,
                    Some(true) if has_name => 0,
                    Some(_) => ICON_GAP,
                };
                (child, width, gap)
            })
        }

        /// Each button with its width in a zone `width` wide, and the gap before it.
        fn fitted(&self, width: i32) -> Vec<(gtk::Widget, i32, i32)> {
            if width < self.named() {
                return self
                    .0
                    .iter()
                    .enumerate()
                    .map(|(at, (child, icon, _))| {
                        (child.clone(), *icon, if at == 0 { 0 } else { TIGHT_GAP })
                    })
                    .collect();
            }
            let widest = self.0.iter().map(|(_, icon, _)| icon + PLACE_ROOM).max();
            let level = (0..=widest.unwrap_or(0))
                .rev()
                .find(|level| self.up_to(*level) <= width);
            self.named_at(level.unwrap_or(0))
                .map(|(child, width, gap)| (child.clone(), width, gap))
                .collect()
        }
    }

    #[derive(Default)]
    pub struct ButtonRow {
        pub(super) zones: OnceCell<[gtk::Box; 3]>,
        pub(super) is_fullscreen: Cell<bool>,
        pub(super) is_spread: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ButtonRow {
        const NAME: &'static str = "BigVideoButtonRow";
        type Type = super::ButtonRow;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("buttonrow");
            klass.set_accessible_role(gtk::AccessibleRole::Generic);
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

        fn places(&self) -> Vec<Places> {
            self.zones().iter().map(Places::of).collect()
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
            let places = self.places();
            let widths = |of: fn(&Places) -> i32| places.iter().map(of).collect::<Vec<_>>();
            let (roomy, named) = (widths(Places::roomy), widths(Places::named));
            if width < 0 || total(&roomy) <= width {
                return roomy;
            }
            let spare = width - total(&named);
            if spare < 0 {
                return widths(Places::icons);
            }
            // Each zone grows by its share of what all would take.
            let wanted = total(&roomy) - total(&named);
            roomy
                .iter()
                .zip(&named)
                .map(|(roomy, named)| named + (roomy - named) * spare / wanted)
                .collect()
        }
    }

    fn total(widths: &[i32]) -> i32 {
        widths.iter().sum::<i32>() + 2 * ZONE_GAP
    }

    /// The width that also keeps the center zone in the middle.
    fn balanced(widths: &[i32]) -> i32 {
        match *widths {
            [start, center, end] => center + 2 * start.max(end) + 2 * ZONE_GAP,
            _ => 0,
        }
    }

    impl WidgetImpl for ButtonRow {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            if orientation == Orientation::Horizontal {
                let icons: Vec<i32> = self.places().iter().map(Places::icons).collect();
                let least = if self.is_fullscreen.get() {
                    FULLSCREEN_WIDTH
                } else {
                    0
                };
                let natural = balanced(&self.widths_in(-1)).max(least);
                return (total(&icons), natural, -1, -1);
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
            // In the middle, unless a side needs the room; the sides beside it,
            // or at the ends of a spread row.
            let center_x = ((width - center_width) / 2)
                .min(width - end_width - ZONE_GAP - center_width)
                .max(start_width + ZONE_GAP);
            let (start_x, end_x) = if self.is_spread.get() {
                (0, width - end_width)
            } else {
                (
                    center_x - ZONE_GAP - start_width,
                    center_x + center_width + ZONE_GAP,
                )
            };
            let mirrored = self.obj().direction() == gtk::TextDirection::Rtl;
            for (zone, x, zone_width) in [
                (start, start_x, start_width),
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
    /// Give `button` a face, without a name for an empty `name`; its accessible
    /// name and tooltip stay.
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
        self.imp().plain_name.replace(name.to_owned());
        self.write();
    }

    /// Write `level` in the name's place, unless `is_normal` and the bar names
    /// its buttons.
    pub(crate) fn set_level(&self, level: &str, is_normal: bool) {
        self.imp()
            .level
            .replace(Some((level.to_owned(), is_normal)));
        self.write();
    }

    /// Write the normal level too.
    pub(crate) fn set_always_level(&self, on: bool) {
        if self.imp().always_level.replace(on) == on {
            return;
        }
        self.write();
        self.queue_resize();
    }

    fn write(&self) {
        let imp = self.imp();
        match &*imp.level.borrow() {
            Some((level, is_normal)) if !is_normal || imp.always_level.get() => {
                imp.name.set_label(level);
            }
            _ => imp.name.set_label(&imp.plain_name.borrow()),
        }
    }

    /// Hold the name at the width of the widest of `levels`, and of the name
    /// itself where the bar writes it, so a new level moves no button.
    pub(crate) fn hold_width(&self, levels: fn() -> Vec<String>) {
        self.imp().levels.set(Some(levels));
        self.queue_resize();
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
        // A name held at its widest text starts right after the icon.
        let align = if place == NamePlace::Beside { 0.0 } else { 0.5 };
        self.name_label().set_xalign(align);
        self.queue_resize();
    }
}

glib::wrapper! {
    /// A zone's buttons in a row: named ones at even steps where there is room,
    /// closer where there is not.
    pub struct PlacesLayout(ObjectSubclass<imp::PlacesLayout>)
        @extends gtk::LayoutManager;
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
            zone.set_layout_manager(Some(glib::Object::new::<PlacesLayout>()));
            zone.set_parent(&row);
        }
        let _ = row.imp().zones.set(zones);
        row
    }

    /// Put the side zones at the row's ends instead of beside the center.
    pub(crate) fn set_spread(&self, on: bool) {
        self.imp().is_spread.set(on);
        self.queue_allocate();
    }

    pub(crate) fn set_fullscreen(&self, on: bool) {
        self.imp().is_fullscreen.set(on);
        self.queue_resize();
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
                &["", ""],
                &["A much longer name", "Cut"],
            ]
            .map(|names| {
                let (zone, faces) = faces(names, place);
                all.extend(faces);
                zone
            });
            let [start, center, end] = zones.clone();
            let row = ButtonRow::new(zones);
            let window = gtk::Window::builder().child(&row).build();
            window.present();
            let shown = |width: i32| {
                let height = row.measure(Orientation::Vertical, width).1;
                row.allocate(width, height, -1, None);
                all.iter()
                    .filter(|face| face.name_label().is_child_visible())
                    .count()
            };
            let bounds = |widget: &gtk::Widget| widget.compute_bounds(&row).unwrap();

            let (icons, natural, ..) = row.measure(Orientation::Horizontal, -1);
            assert_eq!(shown(natural), 4, "the center's two have no name");
            let middle = bounds(center.upcast_ref()).center().x();
            assert!((middle - natural as f32 / 2.0).abs() <= 1.0);
            let step = |zone: &gtk::Box| {
                let first = zone.first_child().unwrap();
                let icon = first.first_child().and_downcast::<ButtonFace>().unwrap();
                (
                    bounds(&first).width(),
                    icon.measure(Orientation::Horizontal, -1).0 + PLACE_ROOM,
                )
            };
            let (width, place_width) = step(&start);
            assert!(
                width >= place_width as f32,
                "a short name has a whole place"
            );

            let least = [&start, &center, &end]
                .map(|zone| imp::Places::of(zone).named())
                .iter()
                .sum::<i32>()
                + 2 * ZONE_GAP;
            assert!(icons < least && least < natural);
            assert_eq!(shown(least), 4, "closer places keep the names");
            assert_eq!(shown(least - 1), 0, "one name does not fit, so none shows");
            assert_eq!(shown(icons), 0);

            // A longer text asks for more, as a translation or bigger font does.
            all[0].set_name("A name that needs more room");
            assert_eq!(shown(least), 0);

            row.set_direction(gtk::TextDirection::Rtl);
            start.set_direction(gtk::TextDirection::Rtl);
            assert_eq!(shown(row.measure(Orientation::Horizontal, -1).1), 4);
            assert!(bounds(start.upcast_ref()).x() > bounds(end.upcast_ref()).x());
            let buttons: Vec<_> = big_gtk_kit::widget_tree::children(&start).collect();
            assert!(bounds(&buttons[0]).x() > bounds(&buttons[1]).x());

            row.set_direction(gtk::TextDirection::Ltr);
            row.set_spread(true);
            assert_eq!(shown(natural + 300), 4);
            assert_eq!(bounds(start.upcast_ref()).x(), 0.0);
            let last = bounds(end.upcast_ref());
            assert_eq!(last.x() + last.width(), (natural + 300) as f32);

            all[0].set_level("80%", false);
            assert_eq!(all[0].name_label().label(), "80%");
            all[0].set_level("100%", true);
            assert_eq!(all[0].name_label().label(), "A name that needs more room");
            all[0].set_always_level(true);
            assert_eq!(all[0].name_label().label(), "100%");

            row.set_fullscreen(true);
            let wide = row.measure(Orientation::Horizontal, -1).1;
            assert!(wide >= FULLSCREEN_WIDTH);
            window.destroy();
        }
    }
}
