//! Words over the picture: their choices beside it, and the editor's part in
//! showing them when their time comes.

use adw::prelude::*;
use big_media_convert::Cut;
use big_video_converter::{Title, TitleSize};
use gtk::{gdk, glib, pango};

use super::clip_pane::LONGEST_PHOTO;
use super::side::{boxed_list, column, heading, heads, page};
use super::title_layer::Touched;
use super::{Editor, Input};
use crate::i18n::i18n;
use crate::video::ui::video_shell::cutting::CutAction;
use crate::video::ui::video_shell::cutting::time_entry::TimeEntry;
use crate::video::ui::video_shell::keyboard::undo_from_entry;

/// How long a title shows at first, in seconds.
const USUAL_SECONDS: f64 = 5.0;
/// The least it shows.
const LEAST_SECONDS: f64 = 0.5;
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

/// One end of the time in which it shows.
struct End {
    root: gtk::Box,
    time: TimeEntry,
}

/// The choices of a title.
pub(super) struct TitlePane {
    pub(super) root: gtk::Box,
    text: (gtk::Entry, glib::SignalHandlerId),
    ends: [End; 2],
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
        let done = gtk::Button::builder()
            .label(i18n("Done"))
            .valign(gtk::Align::Center)
            .build();
        done.connect_clicked({
            let act = act.clone();
            move |_| act(TitleAct::Leave)
        });
        head.append(&done);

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
        let ends = [
            End::new(&i18n("Appears"), input, TitleAct::From),
            End::new(&i18n("Disappears"), input, TitleAct::Until),
        ];
        let times = gtk::Box::builder().spacing(12).homogeneous(true).build();
        for end in &ends {
            times.append(&end.root);
        }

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
            times.upcast_ref(),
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
            ends,
            size: (size, sized),
            place: (place, placed),
            family: (family, lettered),
            color: (color, colored),
            band: (band, banded),
        }
    }

    /// Show the choices of `title`, which is there between these seconds as a
    /// person is told them.
    fn show(&self, title: &Title, (from, until): (f64, f64)) {
        let (text, typed) = &self.text;
        if text.text() != title.text {
            quietly(text, typed, |text| text.set_text(&title.text));
        }
        for (end, second) in self.ends.iter().zip([from, until]) {
            end.time.show(second);
        }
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

impl End {
    fn new(name: &str, input: &relm4::Sender<Input>, act: fn(f64) -> TitleAct) -> Self {
        let label = gtk::Label::builder()
            .label(name)
            .xalign(0.0)
            .css_classes(["heading"])
            .build();
        let time = TimeEntry::new(
            name,
            {
                let input = input.clone();
                move |action: CutAction| _ = input.send(Input::Cut(action))
            },
            {
                let input = input.clone();
                move |second| _ = input.send(Input::Title(act(second)))
            },
        );
        time.entry.set_width_chars(6);
        time.entry.set_hexpand(true);
        let steps = gtk::Box::builder().css_classes(["linked"]).build();
        let step = |icon: &str, told: String, by: f64| {
            let told = told.replace("{name}", name);
            let button = big_gtk_kit::tooltip::icon_button(icon, &told, &["image-button"]);
            let (input, time) = (input.clone(), time.clone());
            button.connect_clicked(move |_| {
                if let Some(second) = time.second() {
                    let _ = input.send(Input::Title(act((second + by).max(0.0))));
                }
            });
            button
        };
        steps.append(&step(
            "go-previous-symbolic",
            i18n("{name}: one second before"),
            -1.0,
        ));
        steps.append(&time.entry);
        steps.append(&step(
            "go-next-symbolic",
            i18n("{name}: one second after"),
            1.0,
        ));
        let root = column(&[label.upcast_ref(), steps.upcast_ref()]);
        Self { root, time }
    }
}

fn choice(title: &str, names: [&str; 3], labels: [String; 3]) -> adw::ToggleGroup {
    let group = adw::ToggleGroup::builder().homogeneous(true).build();
    for (name, label) in names.into_iter().zip(labels) {
        group.add(adw::Toggle::builder().name(name).label(label).build());
    }
    group.update_property(&[gtk::accessible::Property::Label(title)]);
    group
}

fn chosen<T: Copy>(group: &adw::ToggleGroup, ready: [(&str, T); 3]) -> Option<T> {
    let name = group.active_name()?;
    let found = ready.iter().find(|(of, _)| name == *of);
    found.map(|(_, value)| *value)
}

/// Change `widget` without `told` hearing of it.
fn quietly<W: IsA<glib::Object>>(widget: &W, told: &glib::SignalHandlerId, change: impl Fn(&W)) {
    widget.block_signal(told);
    change(widget);
    widget.unblock_signal(told);
}

impl Editor {
    /// Show the titles whose time it is, and what there is to say of all of them.
    pub(super) fn show_titles(&mut self) {
        let marks = &self.marking.marks;
        let titles = marks.titles();
        self.title = self.title.filter(|place| *place < titles.len());
        let second = self.second_of_file();
        let is_cropping = self.side.crop_pane().is_some();
        let places: Vec<_> = titles
            .iter()
            .enumerate()
            .filter(|(_, title)| title.shown.start <= second && second < title.shown.stop)
            .map(|(place, _)| place)
            .filter(|_| self.is_loaded && !is_cropping)
            .collect();
        self.parts.titles.show(titles, &places, self.title);
    }

    /// Say beside the picture which titles there are, and what the chosen one is.
    pub(super) fn list_titles(&mut self) {
        self.show_titles();
        let titles = self.marking.marks.titles();
        let rows: Vec<_> = titles
            .iter()
            .map(|title| (title.text.clone(), self.told(title.shown)))
            .collect();
        let chosen = self.title.and_then(|place| titles.get(place));
        if let Some(title) = chosen {
            self.side.title.show(title, self.told(title.shown));
        }
        self.side.show_titles(rows);
        self.side.show_title(self.title.is_some());
    }

    /// The second of its file that the open clip shows.
    fn second_of_file(&self) -> f64 {
        if let Some(photo) = &self.photo {
            return photo.second();
        }
        let position = self.mpv().map_or(0.0, |mpv| mpv.get_position());
        self.marking.heading_to(position)
    }

    /// The ends of `shown` as a person is told them: seconds of the whole video,
    /// where it has several clips.
    fn told(&self, shown: Cut) -> (f64, f64) {
        if !self.is_film() {
            return (shown.start, shown.stop);
        }
        let marks = &self.marking.marks;
        let place = self.film.place();
        let (before, seconds) = (
            self.film.seconds_before(place, marks),
            self.film.seconds(place, marks),
        );
        let left = marks.left().filter(|_| self.photo.is_none());
        let told = |second: f64| {
            let second = left.as_ref().map_or(second, |left| left.elapsed(second));
            before + second.min(seconds)
        };
        (told(shown.start), told(shown.stop))
    }

    /// The second of the file of the open clip that is `told` so.
    fn untold(&self, told: f64) -> f64 {
        let marks = &self.marking.marks;
        if !self.is_film() {
            return told.min(marks.duration());
        }
        let place = self.film.place();
        let second = told - self.film.seconds_before(place, marks);
        let second = second.clamp(0.0, self.film.seconds(place, marks));
        let left = marks.left().filter(|_| self.photo.is_none());
        left.map_or(second, |left| left.position(second))
    }

    pub(super) fn change_title(&mut self, act: TitleAct) {
        self.take_rows();
        match act {
            TitleAct::Add => {
                self.add_title();
                return;
            }
            TitleAct::Choose(place) => {
                self.choose_title(place);
                self.go_to_title();
                return;
            }
            TitleAct::Touch(Touched::Chosen(place)) => {
                self.choose_title(place);
                return;
            }
            TitleAct::Leave => {
                self.title = None;
                self.list_titles();
                self.side.focus_titles();
                return;
            }
            _ => {}
        }
        if let TitleAct::Touch(Touched::Moved(place, _)) = act {
            self.title = Some(place);
        }
        let Some(place) = self.title else {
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
            self.title = None;
        }
        self.show_edits();
        if is_removal {
            self.side.focus_titles();
        }
    }

    fn add_title(&mut self) {
        let marks = &mut self.marking.marks;
        let shown = if self.photo.is_some() {
            // However long the photo is shown.
            Cut {
                start: 0.0,
                stop: LONGEST_PHOTO,
            }
        } else {
            let duration = marks.duration();
            let position = self
                .screen
                .mpv
                .borrow()
                .as_ref()
                .map(|mpv| mpv.get_position());
            let now = self.marking.heading_to(position.unwrap_or(0.0));
            let start = now.min(duration - LEAST_SECONDS).max(0.0);
            let stop = (start + USUAL_SECONDS).min(duration);
            Cut {
                start,
                stop: stop.max(start + LEAST_SECONDS),
            }
        };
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
        self.choose_title(place);
        self.show_edits();
        self.side.title.type_text();
    }

    fn choose_title(&mut self, place: usize) {
        self.leave_tool();
        self.side.show_music(false);
        self.marking.marks.end_step();
        self.title = Some(place);
        self.list_titles();
        self.parts.split.set_show_sidebar(true);
    }

    /// Go to where the chosen title shows, unless that is here.
    fn go_to_title(&mut self) {
        let titles = self.marking.marks.titles();
        let Some(shown) = self.title.and_then(|at| Some(titles.get(at)?.shown)) else {
            return;
        };
        let second = self.second_of_file();
        if (shown.start..shown.stop).contains(&second) {
            return;
        }
        if self.shows_cards() {
            let (from, _) = self.told(shown);
            let place = self.film.place();
            let before = self.film.seconds_before(place, &self.marking.marks);
            self.go_to_in_clip(from - before);
        } else {
            let mpv = self.mpv();
            self.marking.seek(shown.start, mpv.as_deref());
        }
        self.show_titles();
    }
}

fn change(title: &mut Title, act: TitleAct) {
    match act {
        TitleAct::Text(text) => title.text = text,
        TitleAct::From(second) => {
            title.shown.start = second.min(title.shown.stop - LEAST_SECONDS).max(0.0);
        }
        TitleAct::Until(second) => {
            title.shown.stop = second.max(title.shown.start + LEAST_SECONDS);
        }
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
