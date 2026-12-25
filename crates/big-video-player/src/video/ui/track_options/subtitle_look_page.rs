//! The "Style" page of the subtitle options: a preview over the playing
//! video, the named styles, and the rows that fine-tune the look.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Arc;

use adw::prelude::*;
use gtk::{gdk, pango};

use super::color_choices::{ColorChoices, Swatch};
use super::subtitle_preview::SubtitlePreview;
use super::subtitle_style::{
    Backdrop, Look, NORMAL_MARGIN, NORMAL_SIZE, SubtitleStyle, matching_look, named_looks,
};
use crate::i18n::i18n;
use crate::player::mpv_backend::MpvBackend;
use crate::settings::{Settings, keys};
use big_media_components::text::decimal_text;
use big_media_runtime::i18n::gettext_noop;
use big_media_widgets::input::radio_group::make_radio_group;
use big_player_ui::preference_rows::add_switch_row;

const TEXT_COLORS: [Swatch; 5] = [
    ("#FFFFFFFF", gettext_noop("White")),
    ("#FFFFE14D", gettext_noop("Yellow")),
    ("#FF5CE1F0", gettext_noop("Cyan")),
    ("#FF7EE07E", gettext_noop("Green")),
    ("#FFFF9AD5", gettext_noop("Pink")),
];
const OUTLINE_COLORS: [Swatch; 4] = [
    ("#FF000000", gettext_noop("Black")),
    ("#FF3D3846", gettext_noop("Graphite")),
    ("#FFFFFFFF", gettext_noop("White")),
    ("#FF1A3A6B", gettext_noop("Dark Blue")),
];
const BOX_COLORS: [Swatch; 4] = [
    ("#C0000000", gettext_noop("See-Through Black")),
    ("#FF000000", gettext_noop("Black")),
    ("#C03D3846", gettext_noop("See-Through Graphite")),
    ("#C0FFFFFF", gettext_noop("See-Through White")),
];
/// Sizes offered, in percent of [`NORMAL_SIZE`].
const SIZE_PERCENT: (f64, f64, f64) = (50.0, 200.0, 10.0);
/// Height of a gallery tile's letters, whatever the video's scale.
const TILE_LETTERS: f32 = 26.0;

/// The page's state and every widget that shows it. The page's root keeps it
/// alive; handlers on its widgets hold it weakly.
struct LookPage {
    settings: Settings,
    mpv: Arc<MpvBackend>,
    style: RefCell<SubtitleStyle>,
    margin: Cell<i32>,
    on_change: Rc<dyn Fn()>,
    /// Set while the widgets are being made to show the style.
    updating: Cell<bool>,
    preview: SubtitlePreview,
    gallery: gtk::Box,
    tiles: Vec<(gtk::ToggleButton, SubtitlePreview)>,
    custom: (gtk::ToggleButton, SubtitlePreview),
    /// The last look set by hand, which "Custom" brings back.
    last_custom: RefCell<Option<Look>>,
    font: gtk::FontDialogButton,
    size: SliderRow,
    text_colors: (adw::ActionRow, ColorChoices),
    bold: adw::SwitchRow,
    backdrop: adw::ToggleGroup,
    thickness: SliderRow,
    outline_colors: (adw::ActionRow, ColorChoices),
    box_colors: (adw::ActionRow, ColorChoices),
    shadow: SliderRow,
    margin_row: SliderRow,
    /// The group holding "Back to the Classic Style", shown when it would
    /// change something.
    reset: adw::PreferencesGroup,
}

/// The page: preview pinned on top over `video`, the rest scrolling under
/// it, its style tiles over `still`. `on_change` hears every change, after
/// it is saved and playing.
pub(super) fn page(
    settings: &Settings,
    mpv: &Arc<MpvBackend>,
    video: Option<gdk::Paintable>,
    still: Option<gdk::Paintable>,
    on_change: Rc<dyn Fn()>,
) -> gtk::Widget {
    let page = Rc::new_cyclic(|weak| LookPage::new(weak, settings, mpv, video, still, on_change));
    page.refresh();
    let root = page.layout();
    let keep = Rc::clone(&page);
    root.connect_destroy(move |_| {
        let _ = &keep;
    });
    root.upcast()
}

/// A widget's handler that acts on the page, if the page is still there.
fn on_page<W: ?Sized>(
    page: &Weak<LookPage>,
    act: impl Fn(&LookPage, &W) + 'static,
) -> impl Fn(&W) + 'static {
    let page = page.clone();
    move |widget| {
        if let Some(page) = page.upgrade() {
            act(&page, widget);
        }
    }
}

impl LookPage {
    fn new(
        weak: &Weak<Self>,
        settings: &Settings,
        mpv: &Arc<MpvBackend>,
        video: Option<gdk::Paintable>,
        still: Option<gdk::Paintable>,
        on_change: Rc<dyn Fn()>,
    ) -> Self {
        let preview =
            SubtitlePreview::new(&i18n("Nobody leaves here before sunrise."), video, None);
        preview.set_height_request(136);
        preview.set_margin_start(24);
        preview.set_margin_end(24);
        let (gallery, tiles, custom) = gallery(weak, still);
        let reset = adw::PreferencesGroup::new();
        let restore = adw::ButtonRow::builder()
            .title(i18n("Back to the Classic Style"))
            .build();
        big_gtk_kit::list::offer_activation(&restore);
        restore.connect_activated(on_page(weak, |page, _: &adw::ButtonRow| {
            page.change(|style| {
                style.font.clear();
                style.size = NORMAL_SIZE;
                style.look = named_looks()[0].look.clone();
            });
            page.set_margin(NORMAL_MARGIN);
        }));
        reset.add(&restore);
        Self {
            settings: settings.clone(),
            mpv: Arc::clone(mpv),
            style: RefCell::new(SubtitleStyle::load(settings)),
            margin: Cell::new(settings.get_int(keys::SUB_MARGIN_Y)),
            on_change,
            updating: Cell::new(false),
            preview,
            gallery,
            tiles,
            custom,
            last_custom: RefCell::default(),
            font: font_button(weak),
            size: size_row(weak),
            text_colors: color_row(weak, &i18n("Color"), &TEXT_COLORS, |style, color| {
                style.look.color = color;
            }),
            bold: bold_row(weak),
            backdrop: backdrop_group(weak),
            thickness: number_row(weak, &i18n("Thickness"), |style, value| {
                style.look.outline_size = value;
            }),
            outline_colors: color_row(
                weak,
                &i18n("Outline Color"),
                &OUTLINE_COLORS,
                |style, color| {
                    style.look.outline_color = color;
                },
            ),
            box_colors: color_row(
                weak,
                &i18n("Background Color"),
                &BOX_COLORS,
                |style, color| {
                    style.look.shadow_color = color;
                },
            ),
            shadow: number_row(weak, "", |style, value| style.look.shadow_offset = value),
            margin_row: margin_row(weak, settings),
            reset,
        }
    }

    /// Change the style, then save it, play it and show it.
    fn change(&self, edit: impl FnOnce(&mut SubtitleStyle)) {
        if self.updating.get() {
            return;
        }
        let style = {
            let mut style = self.style.borrow_mut();
            edit(&mut style);
            style.clone()
        };
        style.store(&self.settings);
        style.apply(&self.mpv);
        self.refresh();
        (self.on_change)();
    }

    fn set_margin(&self, margin: i32) {
        self.margin.set(margin);
        let _ = self.settings.put_int(keys::SUB_MARGIN_Y, margin);
        self.mpv.set_sub_margin_y(i64::from(margin));
        self.refresh();
        (self.on_change)();
    }

    /// Make every widget show the current style.
    fn refresh(&self) {
        self.updating.set(true);
        let style = self.style.borrow().clone();
        let margin = self.margin.get();
        self.preview.set_style(&style, margin);
        let matching = matching_look(&style.look);
        self.refresh_gallery(&style, matching);
        self.font
            .set_font_desc(&pango::FontDescription::from_string(&shown_family(
                &self.font,
                &style.font,
            )));
        // The size is a whole font size, so 110% saves as 40 of 36: show the
        // step it came from.
        let step = SIZE_PERCENT.2;
        let percent =
            (f64::from(style.size) * 100.0 / f64::from(NORMAL_SIZE) / step).round() * step;
        self.size.show(percent, format!("{percent:.0}%"));
        self.text_colors.1.show(&style.look.color);
        self.bold.set_active(style.look.bold);
        self.refresh_border(&style);
        self.margin_row.show(f64::from(margin), margin.to_string());
        self.reset.set_visible(
            matching != Some(0)
                || !style.font.is_empty()
                || style.size != NORMAL_SIZE
                || margin != NORMAL_MARGIN,
        );
        self.updating.set(false);
    }

    /// Each tile in its look with the person's font; the matching one
    /// chosen, or "Custom" shown and chosen when none matches.
    fn refresh_gallery(&self, style: &SubtitleStyle, matching: Option<usize>) {
        let margin = self.margin.get();
        for (index, (tile, preview)) in self.tiles.iter().enumerate() {
            let look = named_looks()[index].look.clone();
            preview.set_style(
                &SubtitleStyle {
                    look,
                    ..style.clone()
                },
                margin,
            );
            if matching == Some(index) {
                tile.set_active(true);
            }
        }
        let (custom, custom_preview) = &self.custom;
        if matching.is_none() {
            self.last_custom.replace(Some(style.look.clone()));
            custom.set_active(true);
        }
        let last_custom = self.last_custom.borrow().clone();
        custom.set_visible(last_custom.is_some());
        if let Some(look) = last_custom {
            custom_preview.set_style(
                &SubtitleStyle {
                    look,
                    ..style.clone()
                },
                margin,
            );
        }
    }

    /// The border rows for an outline or a box behind the text.
    fn refresh_border(&self, style: &SubtitleStyle) {
        let look = &style.look;
        let boxed = look.backdrop == Backdrop::Box;
        self.backdrop
            .set_active_name(Some(if boxed { "box" } else { "outline" }));
        self.thickness.row.set_visible(!boxed);
        self.thickness
            .show(look.outline_size, decimal_text(look.outline_size, 1));
        self.outline_colors.0.set_visible(!boxed);
        self.box_colors.0.set_visible(boxed);
        self.outline_colors.1.show(&look.outline_color);
        self.box_colors.1.show(&look.shadow_color);
        let (title, subtitle) = if boxed {
            (i18n("Background Size"), i18n("Space around the text"))
        } else {
            (i18n("Shadow"), i18n("How far the shadow falls"))
        };
        self.shadow.name(&title, &subtitle);
        self.shadow
            .show(look.shadow_offset, decimal_text(look.shadow_offset, 1));
    }

    /// The preview over the scrolling groups.
    fn layout(&self) -> gtk::Box {
        let style_group = adw::PreferencesGroup::builder()
            .title(i18n("Style"))
            .build();
        style_group.add(&self.gallery);
        let text = adw::PreferencesGroup::builder().title(i18n("Text")).build();
        // Rows here only hold their control: Tab goes to the control alone.
        let font_row = adw::ActionRow::builder()
            .title(i18n("Font"))
            .focusable(false)
            .build();
        font_row.add_suffix(&self.font);
        font_row.set_activatable_widget(Some(&self.font));
        text.add(&font_row);
        text.add(&self.size.row);
        text.add(&self.text_colors.0);
        text.add(&self.bold);
        let border = adw::PreferencesGroup::builder()
            .title(i18n("Border"))
            .build();
        let backdrop_row = adw::ActionRow::builder()
            .title(i18n("Type"))
            .focusable(false)
            .build();
        backdrop_row.add_suffix(&self.backdrop);
        border.add(&backdrop_row);
        border.add(&self.thickness.row);
        border.add(&self.outline_colors.0);
        border.add(&self.box_colors.0);
        border.add(&self.shadow.row);
        let position = adw::PreferencesGroup::builder()
            .title(i18n("Position"))
            .build();
        position.add(&self.margin_row.row);
        let mpv = Arc::clone(&self.mpv);
        add_switch_row(
            &position,
            &i18n("Grow With the Window"),
            &i18n("Larger windows show larger subtitles"),
            keys::SUB_SCALE_WITH_WINDOW,
            &self.settings,
            move |grow| mpv.set_sub_scale_with_window(grow),
        );

        let groups = super::page_box();
        for group in [&style_group, &text, &border, &position, &self.reset] {
            groups.append(group);
        }
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&groups)
            .build();
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&self.preview);
        root.append(&scroller);
        root
    }
}

/// The named styles as tiles in one row filling the width, and "Custom"
/// last. A row of equal tiles rather than a flow box: GtkFlowBox keeps Tab
/// on a tile that takes no focus, as all but the chosen one in a radio group.
fn gallery(
    page: &Weak<LookPage>,
    still: Option<gdk::Paintable>,
) -> (
    gtk::Box,
    Vec<(gtk::ToggleButton, SubtitlePreview)>,
    (gtk::ToggleButton, SubtitlePreview),
) {
    let gallery = gtk::Box::builder()
        .homogeneous(true)
        .spacing(12)
        .accessible_role(gtk::AccessibleRole::RadioGroup)
        .build();
    gallery.update_property(&[gtk::accessible::Property::Label(&i18n("Style"))]);
    let mut tiles = Vec::new();
    for (index, named) in named_looks().into_iter().enumerate() {
        let tile = style_tile(&i18n(named.name), still.clone());
        tile.0
            .connect_toggled(on_page(page, move |page, tile: &gtk::ToggleButton| {
                if tile.is_active() {
                    let look = named_looks()[index].look.clone();
                    page.change(|style| style.look = look);
                }
            }));
        tiles.push(tile);
    }
    let custom = style_tile(&i18n("Custom"), still);
    custom
        .0
        .connect_toggled(on_page(page, |page, tile: &gtk::ToggleButton| {
            let look = page.last_custom.borrow().clone();
            if tile.is_active()
                && let Some(look) = look
            {
                page.change(|style| style.look = look);
            }
        }));
    let first = tiles[0].0.clone();
    for (index, (tile, _)) in tiles.iter().chain([&custom]).enumerate() {
        if index > 0 {
            tile.set_group(Some(&first));
        }
        gallery.append(tile);
    }
    let buttons: Vec<gtk::ToggleButton> = tiles
        .iter()
        .chain([&custom])
        .map(|(tile, _)| tile.clone())
        .collect();
    make_radio_group(&buttons);
    (gallery, tiles, custom)
}

fn font_button(page: &Weak<LookPage>) -> gtk::FontDialogButton {
    let font = gtk::FontDialogButton::builder()
        .dialog(&gtk::FontDialog::new())
        .level(gtk::FontLevel::Family)
        .use_font(true)
        .valign(gtk::Align::Center)
        .build();
    font.connect_font_desc_notify(on_page(page, |page, button: &gtk::FontDialogButton| {
        let family = button
            .font_desc()
            .and_then(|description| description.family())
            .map_or_default(|family| family.to_string());
        page.change(|style| style.font = family);
    }));
    font
}

fn size_row(page: &Weak<LookPage>) -> SliderRow {
    let size = SliderRow::new(&i18n("Size"), "", SIZE_PERCENT, true);
    size.scale
        .connect_value_changed(on_page(page, |page, scale: &gtk::Scale| {
            let size = (f64::from(NORMAL_SIZE) * scale.value() / 100.0).round() as i32;
            page.change(|style| style.size = size);
        }));
    size
}

/// A row of slider for a border value from 0 to 6.
fn number_row(page: &Weak<LookPage>, title: &str, set: fn(&mut SubtitleStyle, f64)) -> SliderRow {
    let row = SliderRow::new(title, "", (0.0, 6.0, 0.5), false);
    row.scale
        .connect_value_changed(on_page(page, move |page, scale: &gtk::Scale| {
            let value = scale.value();
            page.change(|style| set(style, value));
        }));
    row
}

fn margin_row(page: &Weak<LookPage>, settings: &Settings) -> SliderRow {
    let row = SliderRow::new(
        &i18n("Height"),
        &i18n("Distance from the bottom of the video"),
        (0.0, 120.0, 2.0),
        false,
    );
    row.scale
        .set_value(f64::from(settings.get_int(keys::SUB_MARGIN_Y)));
    row.scale
        .connect_value_changed(on_page(page, |page, scale: &gtk::Scale| {
            if !page.updating.get() {
                page.set_margin(scale.value().round() as i32);
            }
        }));
    row
}

fn color_row(
    page: &Weak<LookPage>,
    title: &str,
    swatches: &[Swatch],
    set: fn(&mut SubtitleStyle, String),
) -> (adw::ActionRow, ColorChoices) {
    let row = adw::ActionRow::builder()
        .title(title)
        .focusable(false)
        .build();
    let page = page.clone();
    let choices = ColorChoices::new(title, swatches, move |color| {
        if let Some(page) = page.upgrade() {
            page.change(|style| set(style, color));
        }
    });
    row.add_suffix(&choices.root);
    (row, choices)
}

fn bold_row(page: &Weak<LookPage>) -> adw::SwitchRow {
    let bold = adw::SwitchRow::builder()
        .title(i18n("Bold"))
        .subtitle(i18n("Thicker letters are easier to read"))
        .build();
    bold.connect_active_notify(on_page(page, |page, row: &adw::SwitchRow| {
        let bold = row.is_active();
        page.change(|style| style.look.bold = bold);
    }));
    bold
}

fn backdrop_group(page: &Weak<LookPage>) -> adw::ToggleGroup {
    let group = adw::ToggleGroup::builder()
        .valign(gtk::Align::Center)
        .build();
    group.add(
        adw::Toggle::builder()
            .name("outline")
            .label(i18n("Outline"))
            .build(),
    );
    group.add(
        adw::Toggle::builder()
            .name("box")
            .label(i18n("Background"))
            .build(),
    );
    group.connect_active_name_notify(on_page(page, |page, group: &adw::ToggleGroup| {
        let backdrop = if group.active_name().as_deref() == Some("box") {
            Backdrop::Box
        } else {
            Backdrop::Outline
        };
        page.change(|style| style.look.backdrop = backdrop);
    }));
    group
}

/// The family to show for `font`: unset, the one mpv gets for sans-serif.
fn shown_family(widget: &impl IsA<gtk::Widget>, font: &str) -> String {
    if !font.is_empty() {
        return font.to_owned();
    }
    widget
        .pango_context()
        .load_font(&pango::FontDescription::from_string("sans-serif"))
        .and_then(|loaded| loaded.describe().family())
        .map_or_else(|| "sans-serif".to_owned(), |family| family.to_string())
}

/// A row with its title and value on one line over a slider.
struct SliderRow {
    row: adw::PreferencesRow,
    title: gtk::Label,
    subtitle: gtk::Label,
    scale: gtk::Scale,
    value: gtk::Label,
}

impl SliderRow {
    /// `sized` puts a small and a large letter at the slider's ends.
    fn new(title: &str, subtitle: &str, (min, max, step): (f64, f64, f64), sized: bool) -> Self {
        let title_label = gtk::Label::builder().label(title).xalign(0.0).build();
        let subtitle_label = gtk::Label::builder()
            .label(subtitle)
            .xalign(0.0)
            .wrap(true)
            // The theme's row subtitle, the size every other row's has.
            .css_classes(["subtitle"])
            .build();
        let titles = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .hexpand(true)
            .build();
        titles.append(&title_label);
        titles.append(&subtitle_label);
        let value = gtk::Label::builder()
            .css_classes(["numeric"])
            .valign(gtk::Align::Start)
            .build();
        let line = gtk::Box::builder().spacing(12).build();
        line.append(&titles);
        line.append(&value);

        let scale = big_gtk_kit::slider::with_range(gtk::Orientation::Horizontal, min, max, step);
        scale.set_hexpand(true);
        scale.set_draw_value(false);
        scale
            .adjustment()
            .set_page_increment(page_step(min, max, step));
        scale.update_property(&[gtk::accessible::Property::Label(title)]);
        let track = gtk::Box::builder().spacing(12).build();
        if sized {
            track.append(&letter("caption"));
        }
        track.append(&scale);
        if sized {
            track.append(&letter("title-3"));
        }

        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .margin_top(12)
            .margin_bottom(8)
            .margin_start(12)
            .margin_end(12)
            .build();
        content.append(&line);
        content.append(&track);
        let row = adw::PreferencesRow::builder()
            .title(title)
            .activatable(false)
            .focusable(false)
            .child(&content)
            .build();
        // A preferences row names itself only through an action row's labels.
        row.update_property(&[gtk::accessible::Property::Label(title)]);
        Self {
            row,
            title: title_label,
            subtitle: subtitle_label,
            scale,
            value,
        }
    }

    fn show(&self, value: f64, text: String) {
        self.scale.set_value(value);
        self.scale
            .update_property(&[gtk::accessible::Property::ValueText(&text)]);
        self.value.set_label(&text);
    }

    fn name(&self, title: &str, subtitle: &str) {
        self.title.set_label(title);
        self.subtitle.set_label(subtitle);
        self.row.set_title(title);
        self.row
            .update_property(&[gtk::accessible::Property::Label(title)]);
        self.scale
            .update_property(&[gtk::accessible::Property::Label(title)]);
    }
}

/// What PageUp and PageDown move on a slider from `min` to `max` by `step`:
/// about a fifth of the range, on the step grid. GTK's ten steps were most
/// of a short range (Size went 100% to 200% in one press).
fn page_step(min: f64, max: f64, step: f64) -> f64 {
    ((max - min) / step / 5.0).round().max(1.0) * step
}

/// The letter that marks small or large at a size slider's end.
fn letter(class: &str) -> gtk::Label {
    gtk::Label::builder()
        .label("A")
        .css_classes([class])
        .accessible_role(gtk::AccessibleRole::Presentation)
        .build()
}

/// A gallery tile: "Aa" in a style over a still of the video, its name
/// below, and a check when chosen.
fn style_tile(name: &str, still: Option<gdk::Paintable>) -> (gtk::ToggleButton, SubtitlePreview) {
    let preview = SubtitlePreview::new("Aa", still, Some(TILE_LETTERS));
    preview.set_size_request(72, 64);
    let check = gtk::Image::builder()
        .icon_name("object-select-symbolic")
        .halign(gtk::Align::End)
        .valign(gtk::Align::Start)
        .margin_top(4)
        .margin_end(4)
        .css_classes(["tile-check"])
        .build();
    let scene = gtk::Overlay::builder().child(&preview).build();
    scene.add_overlay(&check);
    let label = gtk::Label::builder()
        .label(name)
        .css_classes(["caption"])
        .wrap(true)
        .max_width_chars(12)
        .justify(gtk::Justification::Center)
        .build();
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .build();
    content.append(&scene);
    content.append(&label);
    let tile = gtk::ToggleButton::builder()
        .child(&content)
        .css_classes(["style-tile", "flat"])
        .accessible_role(gtk::AccessibleRole::Radio)
        .build();
    tile.update_property(&[gtk::accessible::Property::Label(name)]);
    tile.bind_property("active", &check, "visible")
        .sync_create()
        .build();
    (tile, preview)
}

#[cfg(test)]
mod tests {
    use super::{SIZE_PERCENT, page_step};

    #[test]
    fn page_keys_move_a_fifth() {
        let (min, max, step) = SIZE_PERCENT;
        assert_eq!(page_step(min, max, step), 30.0);
        assert_eq!(page_step(0.0, 6.0, 0.5), 1.0);
        assert_eq!(page_step(0.0, 120.0, 2.0), 24.0);
        assert_eq!(page_step(0.0, 1.0, 0.5), 0.5);
    }
}
