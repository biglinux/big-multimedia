//! The settings panel's picture pages: how to read the video's colors
//! (HDR), the picture's looks and levels, and zoom, rotation, mirroring and
//! crop, each driving the live `Arc<MpvBackend>` directly.
//!
//! mpv is the source of truth for these live values.

use big_gtk_kit::tooltip;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use adw::prelude::*;
use big_media_components::player_chrome::percent_text;
use big_media_convert::Brightness;
use big_media_widgets::input::debounce::connect_debounced_adjustment;
use big_media_widgets::input::spin_button::{BigSpinRange, accessible_spin_button};
use big_relm4_components::layout::preferences::BigPreferencesGroupSpec;

use big_media_data::i18n::i18n;
use big_media_runtime::player::mpv_backend::MpvBackend;

pub(crate) mod level_row;
mod picture;

use level_row::{LevelRow, LevelSpec, level_list};

pub(super) use picture::build_picture_section;

/// Debounce window for live slider→mpv updates.
const SLIDER_DEBOUNCE: Duration = Duration::from_millis(200);

/// What to cut off each side of the picture as it is seen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CropMargins {
    left: i64,
    right: i64,
    top: i64,
    bottom: i64,
}

impl CropMargins {
    /// The same margins on the frame before it is turned `degrees` clockwise.
    fn before_turn(self, degrees: i64) -> Self {
        let Self {
            left,
            right,
            top,
            bottom,
        } = self;
        match normalize_rotation(degrees) {
            90 => Self {
                left: top,
                right: bottom,
                top: right,
                bottom: left,
            },
            180 => Self {
                left: right,
                right: left,
                top: bottom,
                bottom: top,
            },
            270 => Self {
                left: bottom,
                right: top,
                top: left,
                bottom: right,
            },
            _ => self,
        }
    }
}

/// How the picture's colors are read (`MpvBackend::set_source_colors`),
/// in the order the page lists them.
const SOURCE_COLORS: [&str; 4] = ["auto", "pq", "hlg", "sdr"];

#[derive(Clone, Default)]
pub(crate) struct VideoTransformState {
    hflip: Rc<Cell<bool>>,
    vflip: Rc<Cell<bool>>,
    crop_margins: Rc<Cell<CropMargins>>,
    source_colors: Rc<Cell<usize>>,
}

impl VideoTransformState {
    pub(crate) fn hflip(&self) -> bool {
        self.hflip.get()
    }

    pub(crate) fn vflip(&self) -> bool {
        self.vflip.get()
    }

    pub(crate) fn set_flip(&self, mpv: &MpvBackend, horizontal: bool, vertical: bool) {
        self.hflip.set(horizontal);
        self.vflip.set(vertical);
        mpv.set_video_flip(horizontal, vertical);
    }

    pub(crate) fn crop_margins(&self) -> CropMargins {
        self.crop_margins.get()
    }

    pub(crate) fn set_crop_margins(&self, margins: CropMargins) {
        self.crop_margins.set(margins);
    }

    /// Crop the picture on the sides it shows, however it is turned.
    pub(crate) fn apply_crop(&self, mpv: &MpvBackend) {
        let crop = mpv.source_frame().and_then(|(width, height, turn)| {
            let turn = turn + mpv.get_video_rotate();
            crop_filter_from_margins(width, height, self.crop_margins().before_turn(turn))
        });
        mpv.set_video_crop(&crop.unwrap_or_default());
    }

    pub(crate) fn source_colors_index(&self) -> usize {
        self.source_colors.get()
    }

    pub(crate) fn select_source_colors(&self, mpv: &MpvBackend, index: usize) {
        if index < SOURCE_COLORS.len() {
            self.source_colors.set(index);
            mpv.set_source_colors(SOURCE_COLORS[index]);
        }
    }

    /// Back to trusting the file: colors, a mirror or a crop chosen for one
    /// recording would spoil the next. mpv itself drops the rotation and crop.
    pub(crate) fn reset_for_new_file(&self, mpv: &MpvBackend) {
        if self.source_colors.replace(0) != 0 {
            mpv.set_source_colors("auto");
        }
        if self.hflip() || self.vflip() {
            self.set_flip(mpv, false, false);
        }
        self.set_crop_margins(CropMargins::default());
    }
}

/// What the choice at `index` of [`SOURCE_COLORS`] says of the picture.
pub(crate) fn brightness_of(index: usize) -> Brightness {
    match SOURCE_COLORS.get(index) {
        Some(&"pq") => Brightness::Pq,
        Some(&"hlg") => Brightness::Hlg,
        Some(&"sdr") => Brightness::Standard,
        _ => Brightness::AsWritten,
    }
}

/// The choice in [`SOURCE_COLORS`] that [`brightness_of`] reads as `brightness`.
pub(crate) fn source_colors_of(brightness: Brightness) -> usize {
    (0..SOURCE_COLORS.len())
        .find(|index| brightness_of(*index) == brightness)
        .unwrap_or(0)
}

/// Short names of [`SOURCE_COLORS`], for the choice and its chip.
pub(crate) fn source_color_names() -> [String; 4] {
    [
        i18n("Automatic"),
        i18n("HDR"),
        i18n("HDR (TV)"),
        i18n("Normal"),
    ]
}

fn normalize_rotation(degrees: i64) -> i64 {
    match degrees.rem_euclid(360) {
        1..=134 => 90,
        135..=224 => 180,
        225..=314 => 270,
        _ => 0,
    }
}

fn crop_filter_from_margins(width: i64, height: i64, margins: CropMargins) -> Option<String> {
    if width <= 2 || height <= 2 {
        return None;
    }
    let left = margins.left.clamp(0, width - 2);
    let right = margins.right.clamp(0, width - left - 2);
    let top = margins.top.clamp(0, height - 2);
    let bottom = margins.bottom.clamp(0, height - top - 2);
    if left == 0 && right == 0 && top == 0 && bottom == 0 {
        return None;
    }
    Some(format!(
        "{}x{}+{}+{}",
        width - left - right,
        height - top - bottom,
        left,
        top
    ))
}

/// "Video color": how to read the picture's colors, as four choices in a
/// list, each with a line on when it helps. A grey, washed-out picture is
/// fixed here and by no slider.
fn build_source_colors_group(
    content: &gtk::Box,
    mpv: &Arc<MpvBackend>,
    transform_state: &VideoTransformState,
) {
    let hints = [
        i18n("Uses what the file says"),
        i18n("For a picture that looks grey and washed out"),
        i18n("For some TV broadcasts (HLG)"),
        i18n("Plain colors (SDR)"),
    ];
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    let mut first: Option<gtk::CheckButton> = None;
    for (index, (name, hint)) in source_color_names().into_iter().zip(hints).enumerate() {
        let check = gtk::CheckButton::builder()
            .active(transform_state.source_colors_index() == index)
            .valign(gtk::Align::Center)
            .build();
        check.set_group(first.as_ref());
        first.get_or_insert_with(|| check.clone());
        check.connect_toggled({
            let mpv = Arc::clone(mpv);
            let transform_state = transform_state.clone();
            move |check| {
                if check.is_active() {
                    transform_state.select_source_colors(&mpv, index);
                }
            }
        });
        let row = adw::ActionRow::builder()
            .title(name)
            .subtitle(hint)
            .activatable_widget(&check)
            .build();
        row.add_prefix(&check);
        list.append(&row);
    }
    content.append(&list);
}

fn build_transform_group(
    content: &gtk::Box,
    mpv: &Arc<MpvBackend>,
    transform_state: &VideoTransformState,
    changed: &Rc<dyn Fn()>,
) {
    let group = BigPreferencesGroupSpec::new(i18n("Rotate and Mirror")).build();

    let rotation_row = adw::ActionRow::new();
    rotation_row.set_title(&i18n("Rotation"));
    let rotation_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();
    let rotation_label = gtk::Label::builder()
        .label(rotation_words(normalize_rotation(mpv.get_video_rotate())))
        .width_chars(4)
        .xalign(1.0)
        .build();
    let rotate_left = tooltip::icon_button(
        "object-rotate-left-symbolic",
        &i18n("Rotate Left"),
        &["flat"],
    );
    let rotate_reset =
        tooltip::icon_button("edit-undo-symbolic", &i18n("Reset Rotation"), &["flat"]);
    let rotate_right = tooltip::icon_button(
        "object-rotate-right-symbolic",
        &i18n("Rotate Right"),
        &["flat"],
    );
    rotation_box.append(&rotation_label);
    rotation_box.append(&rotate_left);
    rotation_box.append(&rotate_reset);
    rotation_box.append(&rotate_right);
    rotation_row.add_suffix(&rotation_box);
    group.add(&rotation_row);

    let apply_rotation: Rc<dyn Fn(i64)> = {
        let mpv = Arc::clone(mpv);
        let rotation_label = rotation_label.downgrade();
        let transform_state = transform_state.clone();
        let changed = Rc::clone(changed);
        Rc::new(move |degrees| {
            let normalized = normalize_rotation(degrees);
            if let Some(label) = rotation_label.upgrade() {
                label.set_label(&rotation_words(normalized));
            }
            mpv.set_video_rotate(normalized);
            transform_state.apply_crop(&mpv);
            changed();
        })
    };
    rotate_left.connect_clicked({
        let mpv = Arc::clone(mpv);
        let apply_rotation = apply_rotation.clone();
        move |_| apply_rotation(mpv.get_video_rotate() - 90)
    });
    rotate_reset.connect_clicked({
        let apply_rotation = apply_rotation.clone();
        move |_| apply_rotation(0)
    });
    rotate_right.connect_clicked({
        let mpv = Arc::clone(mpv);
        move |_| apply_rotation(mpv.get_video_rotate() + 90)
    });

    let flip_row = adw::ActionRow::new();
    flip_row.set_title(&i18n("Flip"));
    let flip_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();
    let horizontal_flip_button = gtk::ToggleButton::builder()
        .label(i18n("Horizontal"))
        .active(transform_state.hflip())
        .css_classes(["flat"])
        .build();
    let vertical_flip_button = gtk::ToggleButton::builder()
        .label(i18n("Vertical"))
        .active(transform_state.vflip())
        .css_classes(["flat"])
        .build();
    flip_box.append(&horizontal_flip_button);
    flip_box.append(&vertical_flip_button);
    flip_row.add_suffix(&flip_box);
    group.add(&flip_row);

    horizontal_flip_button.connect_toggled({
        let mpv = Arc::clone(mpv);
        let transform_state = transform_state.clone();
        let changed = Rc::clone(changed);
        move |button| {
            transform_state.set_flip(&mpv, button.is_active(), transform_state.vflip());
            changed();
        }
    });
    vertical_flip_button.connect_toggled({
        let mpv = Arc::clone(mpv);
        let transform_state = transform_state.clone();
        let changed = Rc::clone(changed);
        move |button| {
            transform_state.set_flip(&mpv, transform_state.hflip(), button.is_active());
            changed();
        }
    });

    content.append(&group);
}

fn build_crop_group(
    content: &gtk::Box,
    mpv: &Arc<MpvBackend>,
    transform_state: &VideoTransformState,
    changed: &Rc<dyn Fn()>,
) {
    let group = BigPreferencesGroupSpec::new(i18n("Crop")).build();
    let (width, height, _) = mpv.source_frame().unwrap_or_default();
    group.set_sensitive(width > 2 && height > 2);
    // A turn swaps the sides while the page is open.
    let most = (width.max(height) - 2).max(0);

    let margins = transform_state.crop_margins();
    let left = crop_spin(&i18n("Left"), most, margins.left);
    let right = crop_spin(&i18n("Right"), most, margins.right);
    let top = crop_spin(&i18n("Top"), most, margins.top);
    let bottom = crop_spin(&i18n("Bottom"), most, margins.bottom);

    for (title, spin) in [
        (i18n("Left"), &left),
        (i18n("Right"), &right),
        (i18n("Top"), &top),
        (i18n("Bottom"), &bottom),
    ] {
        let row = adw::ActionRow::new();
        row.set_title(&title);
        row.add_suffix(spin);
        row.set_activatable_widget(Some(spin));
        group.add(&row);
    }

    let reset = gtk::Button::builder()
        .label(i18n("Reset Crop"))
        .halign(gtk::Align::End)
        .css_classes(["flat"])
        .build();
    group.add(&reset);

    let updating = Rc::new(Cell::new(false));
    let apply_crop: Rc<dyn Fn()> = {
        let mpv = Arc::clone(mpv);
        let transform_state = transform_state.clone();
        let updating = updating.clone();
        let changed = Rc::clone(changed);
        let left = left.downgrade();
        let right = right.downgrade();
        let top = top.downgrade();
        let bottom = bottom.downgrade();
        Rc::new(move || {
            if updating.get() {
                return;
            }
            let (Some(left), Some(right), Some(top), Some(bottom)) = (
                left.upgrade(),
                right.upgrade(),
                top.upgrade(),
                bottom.upgrade(),
            ) else {
                return;
            };
            let margins = CropMargins {
                left: left.value() as i64,
                right: right.value() as i64,
                top: top.value() as i64,
                bottom: bottom.value() as i64,
            };
            transform_state.set_crop_margins(margins);
            transform_state.apply_crop(&mpv);
            changed();
        })
    };
    for spin in [&left, &right, &top, &bottom] {
        let apply_crop = apply_crop.clone();
        spin.connect_value_changed(move |_| apply_crop());
    }
    reset.connect_clicked({
        let mpv = Arc::clone(mpv);
        let transform_state = transform_state.clone();
        let changed = Rc::clone(changed);
        move |_| {
            updating.set(true);
            for spin in [&left, &right, &top, &bottom] {
                spin.set_value(0.0);
            }
            updating.set(false);
            transform_state.set_crop_margins(CropMargins::default());
            mpv.set_video_crop("");
            changed();
        }
    });

    content.append(&group);
}

fn crop_spin(label: &str, upper: i64, initial: i64) -> gtk::SpinButton {
    accessible_spin_button(
        label,
        BigSpinRange::new(0.0, upper as f64, 1.0, 10.0),
        initial as f64,
        0,
        6,
    )
}

/// The settings panel's "HDR" section: how to read the video's colors.
pub(super) fn build_hdr_section(
    mpv: &Arc<MpvBackend>,
    transform_state: &VideoTransformState,
) -> gtk::Widget {
    let section = gtk::Box::new(gtk::Orientation::Vertical, 0);
    build_source_colors_group(&section, mpv, transform_state);
    section.upcast()
}

/// A quarter turn in words: "No rotation", "90°".
fn rotation_words(degrees: i64) -> String {
    if degrees == 0 {
        i18n("No rotation")
    } else {
        format!("{degrees}°")
    }
}

/// mpv's zoom (a power of two) as a size: "Original size", "141%".
fn zoom_words(zoom: f64) -> String {
    if zoom.abs() < 0.05 {
        i18n("Original size")
    } else {
        percent_text(2_f64.powf(zoom) * 100.0)
    }
}

/// How much of the picture "Fill the Window" crops away to fill it.
fn fill_words(fill: f64) -> String {
    if fill.abs() < 0.05 {
        i18n("Off")
    } else {
        percent_text(fill * 100.0)
    }
}

/// The settings panel's "Zoom and Position" section: zoom, fill, rotate,
/// mirror and crop. `changed` hears of every turn, mirror and crop, whichever
/// way its control is worked.
pub(super) fn build_framing_section(
    mpv: &Arc<MpvBackend>,
    transform_state: &VideoTransformState,
    changed: &Rc<dyn Fn()>,
) -> gtk::Widget {
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .build();
    let zoom = LevelRow::new(LevelSpec {
        title: i18n("Zoom"),
        subtitle: None,
        range: (0.0, 2.0, 0.1),
        normal: 0.0,
        initial: mpv.get_video_zoom(),
        value_text: zoom_words,
    });
    let fill = LevelRow::new(LevelSpec {
        title: i18n("Fill the Window"),
        subtitle: Some(i18n("Crops the black bars around the picture")),
        range: (0.0, 1.0, 0.1),
        normal: 0.0,
        initial: mpv.get_panscan(),
        value_text: fill_words,
    });
    let zoom_mpv = Arc::clone(mpv);
    connect_debounced_adjustment(&zoom.adjustment, SLIDER_DEBOUNCE, move |value| {
        zoom_mpv.set_video_zoom(value);
    });
    let fill_mpv = Arc::clone(mpv);
    connect_debounced_adjustment(&fill.adjustment, SLIDER_DEBOUNCE, move |value| {
        fill_mpv.set_panscan(value);
    });
    content.append(&level_list([&zoom, &fill]));
    build_transform_group(&content, mpv, transform_state, changed);
    build_crop_group(&content, mpv, transform_state, changed);

    content.upcast()
}

#[cfg(test)]
mod tests {
    use super::{CropMargins, crop_filter_from_margins, normalize_rotation};

    #[test]
    fn rotation_normalizes_to_quarter_turns() {
        assert_eq!(normalize_rotation(0), 0);
        assert_eq!(normalize_rotation(90), 90);
        assert_eq!(normalize_rotation(450), 90);
        assert_eq!(normalize_rotation(-90), 270);
        assert_eq!(normalize_rotation(181), 180);
    }

    #[test]
    fn margins_follow_the_sides_of_a_turned_picture() {
        let seen = CropMargins {
            left: 1,
            right: 2,
            top: 3,
            bottom: 4,
        };
        // Turned a quarter clockwise, the frame's bottom is seen at the left
        // and its left at the top.
        let turned = seen.before_turn(90);
        assert_eq!((turned.bottom, turned.left), (1, 3));
        assert_eq!((turned.top, turned.right), (2, 4));
        assert_eq!(turned.before_turn(270), seen);
        assert_eq!(turned.before_turn(90), seen.before_turn(180));
        assert_eq!(seen.before_turn(0), seen);
    }

    #[test]
    fn crop_filter_omits_zero_crop() {
        assert_eq!(
            crop_filter_from_margins(1920, 1080, CropMargins::default()),
            None
        );
    }

    #[test]
    fn crop_filter_clamps_to_minimum_area() {
        assert_eq!(
            crop_filter_from_margins(
                100,
                80,
                CropMargins {
                    left: 90,
                    right: 90,
                    top: 70,
                    bottom: 70,
                },
            )
            .as_deref(),
            Some("2x2+90+70")
        );
    }

    #[test]
    fn crop_filter_builds_mpv_crop_string() {
        assert_eq!(
            crop_filter_from_margins(
                1920,
                1080,
                CropMargins {
                    left: 10,
                    right: 20,
                    top: 30,
                    bottom: 40,
                },
            )
            .as_deref(),
            Some("1890x1010+10+30")
        );
    }
}
