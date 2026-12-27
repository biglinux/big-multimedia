//! Words over the picture: their choices beside it, and what the editor does
//! with them.

use adw::prelude::*;
use big_video_converter::{Title, TitleSize};
use gtk::{gdk, glib, pango};

use super::laid::{Laid, set_start, set_stop};
use super::shown_times::ShownTimes;
use super::side::{boxed_list, choice, chosen, column, done_button, heading, heads, page, quietly};
use super::title_layer::Touched;
use super::{Editor, Input};
use crate::i18n::i18n;
use crate::video::ui::video_shell::keyboard::undo_from_entry;

/// How long a title shows at first, in seconds.
const USUAL_SECONDS: f64 = 5.0;
/// Letters one title may have.
const MOST_LETTERS: i32 = 300;

/// The sizes, by the name the choice has.
const SIZES: [(&str, TitleSize); 3] = [
    ("small", TitleSize::Small),
    ("medium", TitleSize::Medium),
    ("large", TitleSize::Large),
];
/// How far down the picture each ready place is.
const PLACES: [(&str, f64); 3] = [("top", 0.0), ("middle", 0.5), ("bottom", 1.0)];

/// What a person does with the titles of the open clip.
#[derive(Debug)]
pub(super) enum TitleAct {
    /// Put one over what is shown.
    Add,
    /// This one, by its place among them.
    Choose(usize),
    /// On the picture.
    Touch(Touched),
    Text(String),
    /// Show it from here, in the seconds that a person is told.
    From(f64),
    Until(f64),
    Size(TitleSize),
    /// Put it so far down the picture.
    Place(f64),
    Family(String),
    Color([u8; 3]),
    Band(bool),
    Remove,
    /// From its choices to the tools.
    Leave,
}

/// The choices of a title.
pub(super) struct TitlePane {
    pub(super) root: gtk::Box,
    text: (gtk::Entry, glib::SignalHandlerId),
    times: ShownTimes,
    size: (adw::ToggleGroup, glib::SignalHandlerId),
    place: (adw::ToggleGroup, glib::SignalHandlerId),
    family: (gtk::FontDialogButton, glib::SignalHandlerId),
    color: (gtk::ColorDialogButton, glib::SignalHandlerId),
    band: (adw::SwitchRow, glib::SignalHandlerId),
}

impl TitlePane {
    pub(super) fn new(input: &relm4::Sender<Input>) -> Self {
        let act = {
            let input = input.clone();
            move |act: TitleAct| _ = input.send(Input::Title(act))
        };
        let (head, ..) = heads(&i18n("Title"), &i18n("Drag the text on the picture"));
        head.append(&done_button(input, || Input::Title(TitleAct::Leave)));

        let text = gtk::Entry::builder().max_length(MOST_LETTERS).build();
        // What is typed is undone with everything else.
        undo_from_entry(&text, |_| true, {
            let input = input.clone();
            move |step| _ = input.send(Input::Cut(step))
        });
        let name = i18n("Text");
        text.update_property(&[gtk::accessible::Property::Label(&name)]);
        let typed = text.connect_changed({
            let act = act.clone();
            move |text| act(TitleAct::Text(text.text().into()))
        });
        let times = ShownTimes::new(
            input,
            |second| Input::Title(TitleAct::From(second)),
            |second| Input::Title(TitleAct::Until(second)),
        );

        let sizes = [i18n("Small"), i18n("Medium"), i18n("Large")];
        let size = choice(&i18n("Size"), SIZES.map(|(name, _)| name), sizes);
        let sized = size.connect_active_name_notify({
            let act = act.clone();
            move |group| {
                if let Some(size) = chosen(group, SIZES) {
                    act(TitleAct::Size(size));
                }
            }
        });
        let places = [
            i18n("At the Top"),
            i18n("In the Middle"),
            i18n("At the Bottom"),
        ];
        let place = choice(&i18n("Place"), PLACES.map(|(name, _)| name), places);
        let placed = place.connect_active_name_notify({
            let act = act.clone();
            move |group| {
                if let Some(down) = chosen(group, PLACES) {
                    act(TitleAct::Place(down));
                }
            }
        });

        let family = gtk::FontDialogButton::builder()
            .dialog(&gtk::FontDialog::new())
            .level(gtk::FontLevel::Family)
            .use_font(true)
            .valign(gtk::Align::Center)
            .build();
        let lettered = family.connect_font_desc_notify({
            let act = act.clone();
            move |button| {
                let font = button.font_desc();
                let family = font.and_then(|font| font.family());
                act(TitleAct::Family(family.map_or_default(Into::into)));
            }
        });
        let color = gtk::ColorDialogButton::builder()
            .dialog(&gtk::ColorDialog::builder().with_alpha(false).build())
            .valign(gtk::Align::Center)
            .build();
        let colored = color.connect_rgba_notify({
            let act = act.clone();
            move |button| {
                let rgba = button.rgba();
                let parts = [rgba.red(), rgba.green(), rgba.blue()];
                let color = parts.map(|part| (part * 255.0).round() as u8);
                act(TitleAct::Color(color));
            }
        });
        let row = |title: String, button: &gtk::Widget| {
            let row = adw::ActionRow::builder()
                .title(title)
                .activatable_widget(button)
                .build();
            row.add_suffix(button);
            row
        };
        let band = adw::SwitchRow::builder()
            .title(i18n("Band Behind the Text"))
            .build();
        let banded = band.connect_active_notify({
            let act = act.clone();
            move |band| act(TitleAct::Band(band.is_active()))
        });
        let look = boxed_list(&[
            row(i18n("Font"), family.upcast_ref()).upcast_ref(),
            row(i18n("Color"), color.upcast_ref()).upcast_ref(),
            band.upcast_ref(),
        ]);

        let content = column(&[
            heading(&name).upcast_ref(),
            text.upcast_ref(),
            times.root.upcast_ref(),
            heading(&i18n("Size")).upcast_ref(),
            size.upcast_ref(),
            heading(&i18n("Place")).upcast_ref(),
            place.upcast_ref(),
            look.upcast_ref(),
        ]);
        let remove = gtk::Button::with_label(&i18n("Remove Title"));
        remove.connect_clicked(move |_| act(TitleAct::Remove));
        let root = page(&head, &content, &[remove.upcast()]);
        Self {
            root,
            text: (text, typed),
            times,
            size: (size, sized),
            place: (place, placed),
            family: (family, lettered),
            color: (color, colored),
            band: (band, banded),
        }
    }

    /// Show the choices of `title`, which is there between these seconds as a
    /// person is told them.
    pub(super) fn show(&self, title: &Title, shown: (f64, f64)) {
        let (text, typed) = &self.text;
        if text.text() != title.text {
            quietly(text, typed, |text| text.set_text(&title.text));
        }
        self.times.show(shown);
        let (size, sized) = &self.size;
        let name = SIZES.iter().find(|(_, size)| *size == title.size);
        quietly(size, sized, |size| {
            size.set_active_name(name.map(|(name, _)| *name));
        });
        let (place, placed) = &self.place;
        let (across, down) = title.center;
        let ready = PLACES.iter().find(|(_, ready)| *ready == down);
        let ready = ready.filter(|_| across == 0.5);
        quietly(place, placed, |place| {
            place.set_active_name(ready.map(|(name, _)| *name));
        });
        let (family, lettered) = &self.family;
        let mut font = pango::FontDescription::new();
        let named = Some(&*title.family).filter(|family| !family.is_empty());
        font.set_family(named.unwrap_or("Sans"));
        quietly(family, lettered, |family| family.set_font_desc(&font));
        let (color, colored) = &self.color;
        let [red, green, blue] = title.color.map(|part| f32::from(part) / 255.0);
        quietly(color, colored, |color| {
            color.set_rgba(&gdk::RGBA::new(red, green, blue, 1.0));
        });
        let (band, banded) = &self.band;
        quietly(band, banded, |band| band.set_active(title.has_band));
    }

    /// Have what is typed next replace the text.
    fn type_text(&self) {
        self.text.0.grab_focus();
        self.text.0.select_region(0, -1);
    }
}

impl Editor {
    /// Show the titles whose time it is.
    pub(super) fn show_titles(&self) {
        let titles = self.marking.marks.titles();
        let second = self.second_of_file();
        let is_cropping = self.side.crop_pane().is_some();
        let places: Vec<_> = titles
            .iter()
            .enumerate()
            .filter(|(_, title)| title.shown.start <= second && second < title.shown.stop)
            .map(|(place, _)| place)
            .filter(|_| self.is_loaded && !is_cropping)
            .collect();
        self.parts.titles.show(titles, &places, self.chosen_title());
    }

    fn chosen_title(&self) -> Option<usize> {
        match self.chosen {
            Some(Laid::Title(place)) => Some(place),
            _ => None,
        }
    }

    pub(super) fn change_title(&mut self, act: TitleAct) {
        self.take_rows();
        let place = match act {
            TitleAct::Add => {
                self.add_title();
                return;
            }
            TitleAct::Choose(place) => {
                self.choose_laid(Laid::Title(place));
                let title = self.marking.marks.titles().get(place);
                if let Some(shown) = title.map(|title| title.shown) {
                    self.go_to_shown(shown);
                }
                return;
            }
            TitleAct::Touch(Touched::Chosen(place)) => {
                self.choose_laid(Laid::Title(place));
                return;
            }
            TitleAct::Leave => {
                self.leave_laid();
                return;
            }
            TitleAct::Touch(Touched::Moved(place, _)) => {
                self.chosen = Some(Laid::Title(place));
                Some(place)
            }
            _ => self.chosen_title(),
        };
        let Some(place) = place else {
            return;
        };
        let level = match act {
            TitleAct::Text(_) => Some("title-text"),
            TitleAct::Color(_) => Some("title-color"),
            TitleAct::From(_) => Some("title-start"),
            TitleAct::Until(_) => Some("title-end"),
            _ => None,
        };
        let act = match act {
            TitleAct::From(told) => TitleAct::From(self.untold(told)),
            TitleAct::Until(told) => TitleAct::Until(self.untold(told)),
            act => act,
        };
        let is_removal = matches!(act, TitleAct::Remove);
        self.marking.marks.edit(level, |edits| {
            if is_removal {
                edits.titles.remove(place);
            } else if let Some(title) = edits.titles.get_mut(place) {
                change(title, act);
            }
        });
        if is_removal {
            self.chosen = None;
        }
        self.show_edits();
        if is_removal {
            self.side.focus_laid();
        }
    }

    fn add_title(&mut self) {
        let shown = self.lasting(USUAL_SECONDS);
        let marks = &mut self.marking.marks;
        let is_free = |down: &f64| {
            let together =
                |other: &Title| other.shown.start < shown.stop && shown.start < other.shown.stop;
            let mut others = marks.titles().iter().filter(|other| together(other));
            !others.any(|other| other.center.1 == *down)
        };
        let down = [0.5, 1.0, 0.0].into_iter().find(is_free).unwrap_or(0.5);
        let title = Title {
            text: i18n("Your Text"),
            shown,
            center: (0.5, down),
            size: TitleSize::Medium,
            family: String::new(),
            color: [255; 3],
            has_band: false,
        };
        let place = marks.titles().len();
        marks.edit(None, |edits| edits.titles.push(title));
        self.choose_laid(Laid::Title(place));
        self.show_edits();
        self.side.title.type_text();
    }
}

fn change(title: &mut Title, act: TitleAct) {
    match act {
        TitleAct::Text(text) => title.text = text,
        TitleAct::From(second) => set_start(&mut title.shown, second),
        TitleAct::Until(second) => set_stop(&mut title.shown, second),
        TitleAct::Size(size) => title.size = size,
        TitleAct::Place(down) => title.center = (0.5, down),
        TitleAct::Touch(Touched::Moved(_, center)) => title.center = center,
        TitleAct::Family(family) => title.family = family,
        TitleAct::Color(color) => title.color = color,
        TitleAct::Band(has_band) => title.has_band = has_band,
        TitleAct::Touch(Touched::Chosen(_))
        | TitleAct::Add
        | TitleAct::Choose(_)
        | TitleAct::Remove
        | TitleAct::Leave => {}
    }
}
