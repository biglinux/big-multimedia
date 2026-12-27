//! Photos and marks over the picture: their choices beside it, and what the
//! editor does with them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use adw::prelude::*;
use big_converter_ui::tell;
use big_gtk_kit::tooltip::icon_button;
use big_media_convert::{Cancel, VideoSource};
use big_video_converter::{Mark, MarkShape, OnTop, OnTopKind, still_of};
use gtk::{gdk, gio, glib};

use super::box_layer::{Face, Handled, LEAST_SIDE, Part, Shown};
use super::exact_place::ExactPlace;
use super::laid::{Laid, set_start, set_stop};
use super::pick_dialog::{Wanted, pick};
use super::shown_times::ShownTimes;
use super::side::{boxed_list, choice, chosen, column, done_button, heading, heads, page, quietly};
use super::{Editor, Input};
use crate::i18n::i18n;

/// How long something shows at first, in seconds.
const USUAL_SECONDS: f64 = 5.0;
/// The longer side of a photo on the screen, in pixels.
const LONGEST: u16 = 1600;
/// The longer side of a photo in a corner, as a part of that of the picture.
const IN_CORNER: f64 = 0.36;
/// From there to the edges, and the side of a new mark, as parts of the shorter
/// side of the picture.
const MARGIN: f64 = 0.04;
const NEW_MARK: f64 = 0.3;
/// How far from the one before it another new mark is.
const BESIDE: f64 = 0.05;
const WHOLE: Part = [0.0, 0.0, 1.0, 1.0];
const NEW_COLOR: [u8; 3] = [224, 27, 36];

/// How much of the picture a photo takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Size {
    Corner,
    Half,
    Whole,
}

const SIZES: [(&str, Size); 3] = [
    ("corner", Size::Corner),
    ("half", Size::Half),
    ("whole", Size::Whole),
];
const SHAPES: [(&str, bool); 2] = [("arrow", true), ("circle", false)];

/// What a person does with what is over the picture of the open clip.
#[derive(Debug)]
pub(super) enum OnTopAct {
    /// Ask for a photo to put over it.
    AskPhoto,
    /// Put this one there.
    AddPhoto(PathBuf),
    /// Its pixels, or why there are none.
    PhotoRead(PathBuf, Result<gdk::Texture, String>),
    AddMark,
    /// This one, by its place among them.
    Choose(usize),
    /// On the picture.
    Handle(Handled),
    Size(Size),
    /// An arrow, or else a circle.
    Shape(bool),
    Rotate {
        is_right: bool,
    },
    Color([u8; 3]),
    /// Show it from here, in the seconds that a person is told.
    From(f64),
    Until(f64),
    /// Put this part of [`Part`] at so much of the picture.
    Side(usize, f64),
    Remove,
    /// From its choices to the tools.
    Leave,
}

/// The photos that were read, by where they are.
#[derive(Default)]
pub(super) struct Photos {
    /// With nothing while one is read.
    read: HashMap<PathBuf, Option<Result<gdk::Texture, String>>>,
    /// The one that goes over the picture once it was read.
    adding: Option<PathBuf>,
}

impl Photos {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(super) fn problem(&self, path: &Path) -> Option<&str> {
        let read = self.read.get(path)?.as_ref()?;
        read.as_ref().err().map(String::as_str)
    }

    fn texture(&self, path: &Path) -> Option<&gdk::Texture> {
        self.read.get(path)?.as_ref()?.as_ref().ok()
    }

    /// Read the one at `path`, unless that was asked for before.
    fn ask(&mut self, path: &Path, input: &relm4::Sender<Input>) {
        if self.read.contains_key(path) {
            return;
        }
        self.read.insert(path.to_owned(), None);
        let (path, input) = (path.to_owned(), input.clone());
        glib::spawn_future_local(async move {
            let of = path.clone();
            let read = gio::spawn_blocking(move || {
                let cancel = Cancel::default();
                let source = VideoSource::open(&of, &cancel).map_err(|error| error.to_string())?;
                still_of(&source, LONGEST, &cancel)
            });
            if let Ok(read) = read.await {
                let _ = input.send(Input::OnTop(OnTopAct::PhotoRead(path, read)));
            }
        });
    }
}

/// The choices of a photo or a mark.
pub(super) struct OnTopPane {
    pub(super) root: gtk::Box,
    title: gtk::Label,
    line: gtk::Label,
    photo: gtk::Box,
    size: (adw::ToggleGroup, glib::SignalHandlerId),
    mark: gtk::Box,
    shape: (adw::ToggleGroup, glib::SignalHandlerId),
    direction: adw::ActionRow,
    color: (gtk::ColorDialogButton, glib::SignalHandlerId),
    times: ShownTimes,
    exact: ExactPlace,
    remove: gtk::Button,
}

impl OnTopPane {
    pub(super) fn new(input: &relm4::Sender<Input>) -> Self {
        let act = {
            let input = input.clone();
            move |act: OnTopAct| _ = input.send(Input::OnTop(act))
        };
        let (head, title, line) = heads("", "");
        head.append(&done_button(input, || Input::OnTop(OnTopAct::Leave)));

        let sizes = [i18n("In a Corner"), i18n("Half"), i18n("Whole")];
        let size = choice(&i18n("Size"), SIZES.map(|(name, _)| name), sizes);
        let sized = size.connect_active_name_notify({
            let act = act.clone();
            move |group| {
                if let Some(size) = chosen(group, SIZES) {
                    act(OnTopAct::Size(size));
                }
            }
        });
        let photo = column(&[heading(&i18n("Size")).upcast_ref(), size.upcast_ref()]);

        let shapes = [i18n("Arrow"), i18n("Circle")];
        let shape = choice(&i18n("Shape"), SHAPES.map(|(name, _)| name), shapes);
        let shaped = shape.connect_active_name_notify({
            let act = act.clone();
            move |group| {
                if let Some(is_arrow) = chosen(group, SHAPES) {
                    act(OnTopAct::Shape(is_arrow));
                }
            }
        });
        let direction = adw::ActionRow::builder().title(i18n("Direction")).build();
        for (icon, name, is_right) in [
            ("object-rotate-left-symbolic", i18n("Rotate Left"), false),
            ("object-rotate-right-symbolic", i18n("Rotate Right"), true),
        ] {
            let button = icon_button(icon, &name, &["flat", "circular", "image-button"]);
            button.set_valign(gtk::Align::Center);
            let act = act.clone();
            button.connect_clicked(move |_| act(OnTopAct::Rotate { is_right }));
            direction.add_suffix(&button);
        }
        let color = gtk::ColorDialogButton::builder()
            .dialog(&gtk::ColorDialog::builder().with_alpha(false).build())
            .valign(gtk::Align::Center)
            .build();
        let colored = color.connect_rgba_notify({
            let act = act.clone();
            move |button| act(OnTopAct::Color(rgb(button.rgba())))
        });
        let color_row = adw::ActionRow::builder()
            .title(i18n("Color"))
            .activatable_widget(&color)
            .build();
        color_row.add_suffix(&color);
        let mark = column(&[
            shape.upcast_ref(),
            boxed_list(&[direction.upcast_ref(), color_row.upcast_ref()]).upcast_ref(),
        ]);

        let times = ShownTimes::new(
            input,
            |second| Input::OnTop(OnTopAct::From(second)),
            |second| Input::OnTop(OnTopAct::Until(second)),
        );
        let exact = ExactPlace::new(input, |side, share| {
            Input::OnTop(OnTopAct::Side(side, share))
        });
        let content = column(&[
            photo.upcast_ref(),
            mark.upcast_ref(),
            times.root.upcast_ref(),
            exact.root.upcast_ref(),
        ]);
        let remove = gtk::Button::new();
        remove.connect_clicked(move |_| act(OnTopAct::Remove));
        let root = page(&head, &content, &[remove.clone().upcast()]);
        Self {
            root,
            title,
            line,
            photo,
            size: (size, sized),
            mark,
            shape: (shape, shaped),
            direction,
            color: (color, colored),
            times,
            exact,
            remove,
        }
    }

    /// Show the choices of `one`, which is there between these seconds as a
    /// person is told them. Its photo may have a `problem`, and takes about
    /// `size` of the picture.
    fn show(&self, one: &OnTop, shown: (f64, f64), problem: Option<&str>, size: Option<Size>) {
        self.times.show(shown);
        self.exact.show(Some(one.place));
        let (name, line, remove) = match &one.kind {
            OnTopKind::Photo { .. } => (
                i18n("Photo on Top"),
                problem.map_or_else(
                    || i18n("Drag the photo on the picture"),
                    |problem| {
                        i18n("This photo cannot be shown. {problem}").replace("{problem}", problem)
                    },
                ),
                i18n("Remove Photo"),
            ),
            OnTopKind::Mark(_) => (
                i18n("Arrow or Circle"),
                i18n("Drag it to what you want to point out"),
                i18n("Remove Mark"),
            ),
        };
        self.title.set_label(&name);
        self.line.set_label(&line);
        self.remove.set_label(&remove);
        let mark = match &one.kind {
            OnTopKind::Photo { .. } => None,
            OnTopKind::Mark(mark) => Some(mark),
        };
        self.photo.set_visible(mark.is_none());
        self.mark.set_visible(mark.is_some());
        let (sizes, sized) = &self.size;
        let name = SIZES.iter().find(|(_, of)| Some(*of) == size);
        quietly(sizes, sized, |sizes| {
            sizes.set_active_name(name.map(|(name, _)| *name));
        });
        let Some(mark) = mark else {
            return;
        };
        let is_arrow = matches!(mark.shape, MarkShape::Arrow { .. });
        let (shapes, shaped) = &self.shape;
        let name = SHAPES.iter().find(|(_, of)| *of == is_arrow);
        quietly(shapes, shaped, |shapes| {
            shapes.set_active_name(name.map(|(name, _)| *name));
        });
        self.direction.set_visible(is_arrow);
        let (color, colored) = &self.color;
        quietly(color, colored, |color| color.set_rgba(&rgba(mark.color)));
    }

    fn focus(&self) {
        if self.photo.is_visible() {
            self.size.0.grab_focus();
        } else {
            self.shape.0.grab_focus();
        }
    }
}

pub(super) fn rgb(color: gdk::RGBA) -> [u8; 3] {
    let parts = [color.red(), color.green(), color.blue()];
    parts.map(|part| (part * 255.0).round() as u8)
}

pub(super) fn rgba(color: [u8; 3]) -> gdk::RGBA {
    let [red, green, blue] = color.map(|part| f32::from(part) / 255.0);
    gdk::RGBA::new(red, green, blue, 1.0)
}

/// What to call it in the list of what is over the picture.
pub(super) fn name_of(one: &OnTop) -> String {
    match &one.kind {
        OnTopKind::Photo { path } => file_name(path),
        OnTopKind::Mark(mark) => match mark.shape {
            MarkShape::Arrow { .. } => i18n("Arrow"),
            MarkShape::Circle => i18n("Circle"),
        },
    }
}

fn file_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

impl Editor {
    /// Show what is over the picture now.
    pub(super) fn show_on_top(&mut self) {
        let second = self.second_of_file();
        let is_cropping = self.side.crop_pane().is_some();
        let marks = &self.marking.marks;
        for one in marks.on_top() {
            if let OnTopKind::Photo { path } = &one.kind {
                self.photos.ask(path, &self.input);
            }
        }
        let is_now = |one: &OnTop| (one.shown.start..one.shown.stop).contains(&second);
        let boxes = marks
            .on_top()
            .iter()
            .enumerate()
            .filter(|(_, one)| is_now(one) && self.is_loaded && !is_cropping)
            .map(|(place, one)| Shown {
                place,
                part: one.place,
                face: match &one.kind {
                    OnTopKind::Mark(mark) => Face::Mark(*mark),
                    OnTopKind::Photo { path } => {
                        let photo = self.photos.texture(path).cloned();
                        photo.map_or(Face::Nothing, Face::Photo)
                    }
                },
            })
            .collect();
        self.parts.on_top.show(boxes, self.chosen_on_top());
    }

    /// Show the choices of the one at `place`.
    pub(super) fn show_on_top_pane(&self, place: usize) {
        let Some(one) = self.marking.marks.on_top().get(place) else {
            return;
        };
        let (problem, size) = match &one.kind {
            OnTopKind::Mark(_) => (None, None),
            OnTopKind::Photo { path } => {
                let aspect = self.photos.texture(path).map(aspect);
                let of = |size: &Size| {
                    let place = sized(*size, one.place, aspect?, self.stage());
                    is_same(place, one.place).then_some(*size)
                };
                let sizes = SIZES.map(|(_, size)| size);
                (self.photos.problem(path), sizes.iter().find_map(of))
            }
        };
        let shown = self.told(one.shown);
        self.side.on_top.show(one, shown, problem, size);
    }

    fn chosen_on_top(&self) -> Option<usize> {
        match self.chosen {
            Some(Laid::OnTop(place)) => Some(place),
            _ => None,
        }
    }

    /// The width of the new picture for each of its height.
    fn stage(&self) -> f64 {
        f64::from(self.parts.picture.ratio())
    }

    pub(super) fn change_on_top(&mut self, act: OnTopAct) {
        self.take_rows();
        let chosen = self.chosen_on_top();
        match act {
            OnTopAct::AskPhoto => self.ask_photo(),
            OnTopAct::AddPhoto(path) => {
                // One that could not be read may be there by now.
                if self.photos.problem(&path).is_some() {
                    self.photos.read.remove(&path);
                }
                if let Some(photo) = self.photos.texture(&path).cloned() {
                    self.add_photo(path, &photo);
                } else {
                    self.photos.ask(&path, &self.input);
                    self.photos.adding = Some(path);
                }
            }
            OnTopAct::PhotoRead(path, read) => self.photo_read(path, read),
            OnTopAct::AddMark => self.add_mark(),
            OnTopAct::Choose(place) => {
                self.choose_laid(Laid::OnTop(place));
                let one = self.marking.marks.on_top().get(place);
                if let Some(shown) = one.map(|one| one.shown) {
                    self.go_to_shown(shown);
                }
            }
            OnTopAct::Handle(Handled::Chosen(place)) => {
                if chosen != Some(place) {
                    self.choose_laid(Laid::OnTop(place));
                }
            }
            OnTopAct::Handle(Handled::Grasped(_)) => {}
            OnTopAct::Handle(Handled::Moved(place, part) | Handled::Resized(place, part)) => {
                self.edit_on_top(Some(place), None, |one| one.place = part);
            }
            OnTopAct::Side(side, share) => {
                let least = if side > 1 { LEAST_SIDE } else { 0.0 };
                self.edit_on_top(chosen, Some("on-top-place"), |one| {
                    if let Some(length) = one.place.get_mut(side) {
                        *length = share.max(least);
                    }
                });
            }
            OnTopAct::Size(size) => self.size_photo(size),
            OnTopAct::Shape(is_arrow) => self.edit_mark(None, |mark| {
                mark.shape = if is_arrow {
                    MarkShape::Arrow { eighths: 1 }
                } else {
                    MarkShape::Circle
                };
            }),
            OnTopAct::Rotate { is_right } => self.edit_mark(None, |mark| {
                if let MarkShape::Arrow { eighths } = &mut mark.shape {
                    *eighths = (*eighths + if is_right { 1 } else { 7 }) % 8;
                }
            }),
            OnTopAct::Color(color) => {
                self.edit_mark(Some("on-top-color"), |mark| mark.color = color);
            }
            OnTopAct::From(told) => {
                let second = self.untold(told);
                self.edit_on_top(chosen, Some("on-top-start"), |one| {
                    set_start(&mut one.shown, second);
                });
            }
            OnTopAct::Until(told) => {
                let second = self.untold(told);
                self.edit_on_top(chosen, Some("on-top-end"), |one| {
                    set_stop(&mut one.shown, second);
                });
            }
            OnTopAct::Remove => {
                if let Some(place) = chosen {
                    self.marking.marks.edit(None, |edits| {
                        edits.on_top.remove(place);
                    });
                    self.chosen = None;
                    self.show_edits();
                    self.side.focus_laid();
                }
            }
            OnTopAct::Leave => self.leave_laid(),
        }
    }

    fn edit_on_top(
        &mut self,
        place: Option<usize>,
        level: Option<&'static str>,
        change: impl FnOnce(&mut OnTop),
    ) {
        let Some(place) = place else {
            return;
        };
        self.marking.marks.edit(level, |edits| {
            if let Some(one) = edits.on_top.get_mut(place) {
                change(one);
            }
        });
        self.show_edits();
    }

    fn edit_mark(&mut self, level: Option<&'static str>, change: impl FnOnce(&mut Mark)) {
        self.edit_on_top(self.chosen_on_top(), level, |one| {
            if let OnTopKind::Mark(mark) = &mut one.kind {
                change(mark);
            }
        });
    }

    fn ask_photo(&mut self) {
        if !self.is_picking() {
            let near = self.film.open().path.parent();
            self.picking = Some(pick(&self.root, near, Wanted::Photo, &self.input));
        }
    }

    fn photo_read(&mut self, path: PathBuf, read: Result<gdk::Texture, String>) {
        let is_new = self
            .photos
            .adding
            .take_if(|adding| *adding == path)
            .is_some();
        if let (true, Err(problem)) = (is_new, &read) {
            let heading = i18n("{name} cannot be shown").replace("{name}", &file_name(&path));
            tell(&self.root, &heading, problem);
        }
        self.photos.read.insert(path.clone(), Some(read));
        match self.photos.texture(&path).cloned() {
            Some(photo) if is_new => self.add_photo(path, &photo),
            _ => self.list_laid(),
        }
    }

    fn add_photo(&mut self, path: PathBuf, photo: &gdk::Texture) {
        let place = sized(Size::Corner, WHOLE, aspect(photo), self.stage());
        self.add_on_top(OnTopKind::Photo { path }, place);
    }

    fn add_mark(&mut self) {
        let stage = self.stage();
        let (width, height) = (NEW_MARK / stage.max(1.0), NEW_MARK * stage.min(1.0));
        let beside = BESIDE * (self.marking.marks.on_top().len() % 5) as f64;
        // It points at the middle.
        let place = [0.5 - width + beside, 0.5 - height + beside, width, height];
        let mark = Mark {
            shape: MarkShape::Arrow { eighths: 1 },
            color: NEW_COLOR,
        };
        self.add_on_top(OnTopKind::Mark(mark), place);
    }

    fn add_on_top(&mut self, kind: OnTopKind, place: Part) {
        let one = OnTop {
            kind,
            shown: self.lasting(USUAL_SECONDS),
            place,
        };
        let marks = &mut self.marking.marks;
        let last = marks.on_top().len();
        marks.edit(None, |edits| edits.on_top.push(one));
        self.choose_laid(Laid::OnTop(last));
        self.show_edits();
        self.side.on_top.focus();
    }

    fn size_photo(&mut self, size: Size) {
        let chosen = self.chosen_on_top();
        let one = chosen.and_then(|place| self.marking.marks.on_top().get(place));
        let Some(OnTopKind::Photo { path }) = one.map(|one| &one.kind) else {
            return;
        };
        let aspect = self.photos.texture(path).map_or(1.0, aspect);
        let stage = self.stage();
        self.edit_on_top(chosen, None, |one| {
            one.place = sized(size, one.place, aspect, stage);
        });
    }
}

/// The width of `photo` for each of its height.
fn aspect(photo: &gdk::Texture) -> f64 {
    f64::from(photo.width()) / f64::from(photo.height().max(1))
}

/// Where a photo that is at `place` goes to take `size` of the picture: near to
/// where it is. `aspect` and `stage` are the width of both for each of their
/// height.
fn sized(size: Size, place: Part, aspect: f64, stage: f64) -> Part {
    let [left, top, width, height] = place;
    // One in the middle goes up and to the right, where there are the least words.
    let is_right = left + width / 2.0 > 0.499;
    let is_below = top + height / 2.0 > 0.501;
    match size {
        Size::Whole => WHOLE,
        Size::Half if stage >= 1.0 => [if is_right { 0.5 } else { 0.0 }, 0.0, 0.5, 1.0],
        Size::Half => [0.0, if is_below { 0.5 } else { 0.0 }, 1.0, 0.5],
        Size::Corner => {
            let shape = aspect / stage;
            let (width, height) = (IN_CORNER * shape.min(1.0), IN_CORNER / shape.max(1.0));
            let (across, down) = (MARGIN / stage.max(1.0), MARGIN * stage.min(1.0));
            let near = |is_after: bool, length: f64, margin: f64| {
                if is_after {
                    1.0 - length - margin
                } else {
                    margin
                }
            };
            [
                near(is_right, width, across),
                near(is_below, height, down),
                width,
                height,
            ]
        }
    }
}

fn is_same(one: Part, other: Part) -> bool {
    one.iter()
        .zip(other)
        .all(|(one, other)| (one - other).abs() < 0.001)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_photo_takes_a_corner_or_a_half() {
        let wide = 16.0 / 9.0;
        let at_right = [0.6, 0.1, 0.2, 0.2];
        let corner = sized(Size::Corner, at_right, wide, wide);
        assert!(is_same(corner, [0.6175, 0.04, 0.36, 0.36]), "{corner:?}");
        // One held upright is as high, and keeps its shape.
        let [left, top, width, height] = sized(Size::Corner, corner, 1.0 / wide, wide);
        assert!((height - 0.36).abs() < 1e-9 && (width / height * wide * wide - 1.0).abs() < 1e-9);
        assert!((left + width - 0.9775).abs() < 1e-9 && (top - 0.04).abs() < 1e-9);

        assert_eq!(sized(Size::Half, at_right, 1.0, wide), [0.5, 0.0, 0.5, 1.0]);
        let tall = sized(Size::Half, [0.1, 0.7, 0.2, 0.2], 1.0, 1.0 / wide);
        assert_eq!(tall, [0.0, 0.5, 1.0, 0.5]);
    }
}
