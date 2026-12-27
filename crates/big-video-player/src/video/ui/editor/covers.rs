//! Hiding a part of the picture: its choices beside it, and what the editor does
//! with the boxes over it.

use adw::prelude::*;
use big_media_convert::{Cover, Place};
use big_media_data::i18n::ni18n;
use big_relm4_components::input::spin_row;
use gtk::glib;

use super::clip_pane::LONGEST_PHOTO;
use super::cover_layer::{Handled, LEAST_SIDE, Part};
use super::laid::{Laid, set_start, set_stop};
use super::shown_times::ShownTimes;
use super::side::{
    boxed_list, choice, chosen, column, done_button, heading, heads, page, quietly,
    undo_from_number,
};
use super::{Editor, Input};
use crate::i18n::i18n;

/// Where a new one is: in the middle of the picture.
const FIRST: Part = [0.35, 0.4, 0.3, 0.2];
/// How far from the one before it another new one is.
const BESIDE: f64 = 0.05;
/// Places this near in time are one, in seconds.
const SAME: f64 = 0.05;

const WAYS: [(&str, bool); 2] = [("cover", false), ("blur", true)];

/// What a person does with the covers of the open clip.
#[derive(Debug)]
pub(super) enum CoverAct {
    /// Put one over what is shown.
    Add,
    /// This one, by its place among them.
    Choose(usize),
    /// On the picture.
    Handle(Handled),
    /// Blur what it hides, or cover it.
    Blur(bool),
    /// Hide it from here, in the seconds that a person is told.
    From(f64),
    Until(f64),
    /// Put this part of [`Part`] at so much of the picture in sight.
    Side(usize, f64),
    /// Go to the next place that it goes to, or the one before.
    GoToPlace {
        is_next: bool,
    },
    /// It does not go to where it is now.
    RemovePlace,
    Remove,
    /// From its choices to the tools.
    Leave,
}

/// The choices of a cover.
pub(super) struct CoverPane {
    pub(super) root: gtk::Box,
    way: (adw::ToggleGroup, glib::SignalHandlerId),
    /// Said of a blur alone.
    warning: gtk::Label,
    times: ShownTimes,
    motion: Motion,
    exact: adw::ExpanderRow,
    /// In the order of [`Part`].
    sides: [(adw::SpinRow, glib::SignalHandlerId); 4],
}

/// The places between which it goes.
struct Motion {
    root: gtk::Box,
    /// Between more than one.
    way: gtk::Box,
    told: gtk::Label,
    before: gtk::Button,
    next: gtk::Button,
    remove: gtk::Button,
}

/// What there is to say of the chosen cover at the second shown.
struct Now {
    /// Where it is, if it is there.
    part: Option<Part>,
    places: usize,
    /// It goes to one of its places before, and after.
    has_before: bool,
    has_next: bool,
    is_place: bool,
}

impl CoverPane {
    pub(super) fn new(input: &relm4::Sender<Input>) -> Self {
        let act = {
            let input = input.clone();
            move |act: CoverAct| _ = input.send(Input::Cover(act))
        };
        let (head, ..) = heads(
            &i18n("Cover or Blur"),
            &i18n("Drag the box over what you want to hide"),
        );
        head.append(&done_button(input, || Input::Cover(CoverAct::Leave)));

        let names = WAYS.map(|(name, _)| name);
        let labels = [i18n("Cover It"), i18n("Blur It")];
        let way = choice(&i18n("How to Hide It"), names, labels);
        let hidden = way.connect_active_name_notify({
            let act = act.clone();
            move |group| {
                if let Some(is_blur) = chosen(group, WAYS) {
                    act(CoverAct::Blur(is_blur));
                }
            }
        });
        let warning = line(&i18n(
            "Cover passwords and addresses: what is blurred can sometimes be read.",
        ));
        let times = ShownTimes::new(
            input,
            |second| Input::Cover(CoverAct::From(second)),
            |second| Input::Cover(CoverAct::Until(second)),
        );
        let motion = Motion::new(input);

        let titles = [i18n("Left"), i18n("Top"), i18n("Width"), i18n("Height")];
        let mut side = 0..;
        let sides = titles.map(|title| {
            let row = spin_row::with_range(0.0, 100.0, 1.0);
            row.set_title(&title);
            undo_from_number(&row, input);
            let (act, side) = (act.clone(), side.next().unwrap_or_default());
            let told = row.connect_value_notify(move |row| {
                act(CoverAct::Side(side, row.value() / 100.0));
            });
            (row, told)
        });
        let exact = adw::ExpanderRow::builder()
            .title(i18n("Exact Place and Size"))
            .subtitle(i18n("In percent of the picture"))
            .build();
        for (row, _) in &sides {
            exact.add_row(row);
        }
        let content = column(&[
            way.upcast_ref(),
            warning.upcast_ref(),
            times.root.upcast_ref(),
            motion.root.upcast_ref(),
            boxed_list(&[exact.upcast_ref()]).upcast_ref(),
        ]);
        let remove = gtk::Button::with_label(&i18n("Remove Cover"));
        remove.connect_clicked(move |_| act(CoverAct::Remove));
        let root = page(&head, &content, &[remove.upcast()]);
        Self {
            root,
            way: (way, hidden),
            warning,
            times,
            motion,
            exact,
            sides,
        }
    }

    /// Show the choices of `cover`, which is there between these seconds as a
    /// person is told them.
    pub(super) fn show(&self, cover: &Cover, shown: (f64, f64)) {
        let (way, hidden) = &self.way;
        let name = WAYS.iter().find(|(_, is_blur)| *is_blur == cover.is_blur);
        quietly(way, hidden, |way| {
            way.set_active_name(name.map(|(name, _)| *name));
        });
        self.warning.set_visible(cover.is_blur);
        self.times.show(shown);
    }

    /// Say where it is `now`. A cover over a photo goes nowhere.
    fn show_now(&self, now: &Now, is_photo: bool) {
        let motion = &self.motion;
        motion.root.set_visible(!is_photo);
        motion.way.set_visible(now.places > 1);
        let told = ni18n(
            "The box goes to {count} place",
            "The box goes to {count} places",
            now.places as u64,
        );
        motion
            .told
            .set_label(&told.replace("{count}", &now.places.to_string()));
        motion.before.set_sensitive(now.has_before);
        motion.next.set_sensitive(now.has_next);
        motion.remove.set_sensitive(now.is_place);
        self.exact.set_sensitive(now.part.is_some());
        for ((row, told), side) in self.sides.iter().zip(now.part.into_iter().flatten()) {
            quietly(row, told, |row| row.set_value((side * 100.0).round()));
        }
    }

    pub(super) fn focus(&self) {
        self.way.0.grab_focus();
    }
}

impl Motion {
    fn new(input: &relm4::Sender<Input>) -> Self {
        let button = |label: &str, act: fn() -> CoverAct| {
            let button = gtk::Button::with_label(label);
            let input = input.clone();
            button.connect_clicked(move |_| _ = input.send(Input::Cover(act())));
            button
        };
        let before = button(&i18n("Previous Place"), || CoverAct::GoToPlace {
            is_next: false,
        });
        let next = button(&i18n("Next Place"), || CoverAct::GoToPlace {
            is_next: true,
        });
        let steps = gtk::Box::builder().spacing(8).homogeneous(true).build();
        steps.append(&before);
        steps.append(&next);
        let remove = button(&i18n("Remove This Place"), || CoverAct::RemovePlace);
        let told = line("");
        let way = column(&[told.upcast_ref(), steps.upcast_ref(), remove.upcast_ref()]);
        let root = column(&[
            heading(&i18n("If What You Hide Moves")).upcast_ref(),
            line(&i18n(
                "Go to another moment and drag the box there too. It moves from one place to the next.",
            ))
            .upcast_ref(),
            way.upcast_ref(),
        ]);
        Self {
            root,
            way,
            told,
            before,
            next,
            remove,
        }
    }
}

fn line(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dimmed"])
        .build()
}

impl Editor {
    /// Show the boxes whose time it is, and hide what is under all of them but
    /// the one that is held.
    pub(super) fn show_covers(&mut self) {
        let marks = &self.marking.marks;
        let covers = marks.covers();
        let chosen = self.chosen_cover();
        let second = self.second_of_cover();
        let edits = (!covers.is_empty() && self.is_loaded).then(|| marks.edits());
        let seen = edits.and_then(|edits| Some((self.picture.seen(&edits)?, edits.crop)));
        let Some((seen, crop)) = seen else {
            self.parts.covers.show(Vec::new(), None);
            if let Some(mpv) = self.mpv().filter(|_| covers.is_empty()) {
                self.picture.hide(Vec::new(), &mpv);
            }
            return;
        };
        let now = self.second_of_file();
        let is_now = |cover: &Cover| (cover.shown.start..cover.shown.stop).contains(&now);
        let part_of = |cover: &Cover| {
            let (left, top) = cover.at(second);
            seen.part([left, top, cover.width, cover.height], crop)
        };
        if let Some(cover) = chosen.and_then(|place| covers.get(place)) {
            let is_near = |place: &Place| (place.second - second).abs() <= SAME;
            let now = Now {
                part: is_now(cover).then(|| part_of(cover)),
                places: cover.places.len(),
                has_before: neighbor(cover, second, false).is_some(),
                has_next: neighbor(cover, second, true).is_some(),
                is_place: cover.places.iter().any(is_near),
            };
            self.side.cover.show_now(&now, self.photo.is_some());
        }
        let is_cropping = self.side.crop_pane().is_some();
        let boxes = covers
            .iter()
            .enumerate()
            .filter(|(_, cover)| is_now(cover) && !is_cropping)
            .map(|(place, cover)| (place, part_of(cover)))
            .collect();
        self.parts.covers.show(boxes, chosen);

        let hiding = covers
            .iter()
            .enumerate()
            .filter(|(place, _)| self.grasped != Some(*place));
        let hiding = if self.photo.is_some() {
            // mpv holds a photo at its first moment.
            hiding
                .filter(|(_, cover)| is_now(cover))
                .map(|(_, cover)| {
                    let mut cover = cover.clone();
                    (cover.shown.start, cover.shown.stop) = (0.0, LONGEST_PHOTO);
                    cover
                })
                .collect()
        } else {
            hiding.map(|(_, cover)| cover.clone()).collect()
        };
        if let Some(mpv) = self.mpv() {
            self.picture.hide(hiding, &mpv);
        }
    }

    fn chosen_cover(&self) -> Option<usize> {
        match self.chosen {
            Some(Laid::Cover(place)) => Some(place),
            _ => None,
        }
    }

    /// The second at which a cover is where it shows. Over a photo it goes
    /// nowhere.
    fn second_of_cover(&self) -> f64 {
        if self.photo.is_some() {
            0.0
        } else {
            self.second_of_file()
        }
    }

    pub(super) fn change_cover(&mut self, act: CoverAct) {
        self.take_rows();
        let chosen = self.chosen_cover();
        match act {
            CoverAct::Add => self.add_cover(),
            CoverAct::Choose(place) => {
                self.choose_laid(Laid::Cover(place));
                let cover = self.marking.marks.covers().get(place);
                if let Some(shown) = cover.map(|cover| cover.shown) {
                    self.go_to_shown(shown);
                }
            }
            CoverAct::Handle(Handled::Chosen(place)) => {
                if chosen != Some(place) {
                    self.choose_laid(Laid::Cover(place));
                }
            }
            CoverAct::Handle(Handled::Grasped(place)) => {
                // Where it is put is where it is at one moment.
                self.marking.pause(self.mpv().as_deref());
                self.grasped = Some(place);
                self.show_covers();
            }
            CoverAct::Handle(Handled::Moved(place, part)) => {
                self.grasped = None;
                self.put_cover(place, part, None);
            }
            CoverAct::Handle(Handled::Resized(place, part)) => {
                self.grasped = None;
                self.resize_cover(place, part, None);
            }
            CoverAct::Side(side, share) => self.set_side(side, share),
            CoverAct::GoToPlace { is_next } => {
                let second = self.second_of_cover();
                let cover = chosen.and_then(|place| self.marking.marks.covers().get(place));
                if let Some(second) = cover.and_then(|cover| neighbor(cover, second, is_next)) {
                    self.go_to_in_file(second);
                }
            }
            CoverAct::Remove => {
                if let Some(place) = chosen {
                    self.marking.marks.edit(None, |edits| {
                        edits.covers.remove(place);
                    });
                    self.chosen = None;
                    self.show_edits();
                    self.side.focus_laid();
                }
            }
            CoverAct::Leave => self.leave_laid(),
            CoverAct::Blur(is_blur) => {
                self.edit_cover(chosen, None, |cover| cover.is_blur = is_blur);
            }
            CoverAct::From(told) => {
                let second = self.untold(told);
                self.edit_cover(chosen, Some("cover-start"), |cover| {
                    set_start(&mut cover.shown, second);
                });
            }
            CoverAct::Until(told) => {
                let second = self.untold(told);
                self.edit_cover(chosen, Some("cover-end"), |cover| {
                    set_stop(&mut cover.shown, second);
                });
            }
            CoverAct::RemovePlace => {
                let second = self.second_of_cover();
                self.edit_cover(chosen, None, |cover| remove_place(cover, second));
            }
        }
    }

    fn edit_cover(
        &mut self,
        place: Option<usize>,
        level: Option<&'static str>,
        change: impl FnOnce(&mut Cover),
    ) {
        let Some(place) = place else {
            return;
        };
        self.marking.marks.edit(level, |edits| {
            if let Some(cover) = edits.covers.get_mut(place) {
                change(cover);
            }
        });
        self.show_edits();
    }

    /// `part` of the picture in sight, in that of its file.
    fn in_file(&self, part: Part) -> Option<Part> {
        let edits = self.marking.marks.edits();
        let seen = self.picture.seen(&edits)?;
        Some(seen.part_of_file(part, edits.crop))
    }

    /// Have the cover at `place` be here at the second shown.
    fn put_cover(&mut self, place: usize, part: Part, level: Option<&'static str>) {
        let second = self.second_of_cover();
        let Some([left, top, ..]) = self.in_file(part) else {
            return;
        };
        self.edit_cover(Some(place), level, |cover| {
            put(cover, Place { second, left, top });
        });
    }

    /// Give the cover at `place` these edges at the second shown. Where else it
    /// goes, they are as much farther.
    fn resize_cover(&mut self, place: usize, part: Part, level: Option<&'static str>) {
        let second = self.second_of_cover();
        if let Some(part) = self.in_file(part) {
            self.edit_cover(Some(place), level, |cover| resize(cover, second, part));
        }
    }

    fn set_side(&mut self, side: usize, share: f64) {
        let second = self.second_of_cover();
        let edits = self.marking.marks.edits();
        let place = self.chosen_cover();
        let cover = place.and_then(|place| edits.covers.get(place));
        let (Some(place), Some(cover), Some(seen)) = (place, cover, self.picture.seen(&edits))
        else {
            return;
        };
        let (left, top) = cover.at(second);
        let mut part = seen.part([left, top, cover.width, cover.height], edits.crop);
        let is_length = side > 1;
        if let Some(length) = part.get_mut(side) {
            *length = if is_length {
                share.max(LEAST_SIDE)
            } else {
                share
            };
        }
        if is_length {
            self.resize_cover(place, part, Some("cover-size"));
        } else {
            self.put_cover(place, part, Some("cover-place"));
        }
    }

    fn add_cover(&mut self) {
        // What it hides may be there for long.
        let shown = self.lasting(f64::INFINITY);
        let place = self.marking.marks.covers().len();
        let [left, top, width, height] = FIRST;
        let beside = BESIDE * (place % 5) as f64;
        let Some(part) = self.in_file([left + beside, top + beside, width, height]) else {
            return;
        };
        let [left, top, width, height] = part;
        let second = self.second_of_cover();
        let cover = Cover {
            is_blur: false,
            shown,
            width,
            height,
            places: vec![Place { second, left, top }],
        };
        self.marking
            .marks
            .edit(None, |edits| edits.covers.push(cover));
        self.choose_laid(Laid::Cover(place));
        self.show_edits();
        self.side.cover.focus();
    }
}

/// The second of the place after this one that `cover` goes to, or before it.
fn neighbor(cover: &Cover, second: f64, is_next: bool) -> Option<f64> {
    let mut seconds = cover.places.iter().map(|place| place.second);
    if is_next {
        seconds.find(|other| *other > second + SAME)
    } else {
        seconds.rfind(|other| *other < second - SAME)
    }
}

fn put(cover: &mut Cover, place: Place) {
    let is_near = |other: &&mut Place| (other.second - place.second).abs() <= SAME;
    if let Some(same) = cover.places.iter_mut().find(is_near) {
        (same.left, same.top) = (place.left, place.top);
        return;
    }
    let later = |other: &Place| other.second < place.second;
    let at = cover.places.partition_point(later);
    cover.places.insert(at, place);
}

fn resize(cover: &mut Cover, second: f64, [left, top, width, height]: Part) {
    let before = cover.at(second);
    for place in &mut cover.places {
        place.left += left - before.0;
        place.top += top - before.1;
    }
    (cover.width, cover.height) = (width, height);
}

fn remove_place(cover: &mut Cover, second: f64) {
    if cover.places.len() > 1 {
        cover
            .places
            .retain(|place| (place.second - second).abs() > SAME);
    }
}

#[cfg(test)]
mod tests {
    use big_media_convert::Cut;

    use super::*;

    fn cover(places: &[(f64, f64)]) -> Cover {
        let place = |&(second, left): &(f64, f64)| Place {
            second,
            left,
            top: 0.5,
        };
        Cover {
            is_blur: false,
            shown: Cut {
                start: 0.0,
                stop: 9.0,
            },
            width: 0.25,
            height: 0.25,
            places: places.iter().map(place).collect(),
        }
    }

    #[test]
    fn dragging_at_another_moment_moves_it() {
        let mut moving = cover(&[(1.0, 0.0)]);
        let at = |second: f64, left: f64| Place {
            second,
            left,
            top: 0.5,
        };
        put(&mut moving, at(3.0, 0.5));
        put(&mut moving, at(2.0, 0.125));
        assert_eq!(moving, cover(&[(1.0, 0.0), (2.0, 0.125), (3.0, 0.5)]));
        put(&mut moving, at(2.04, 0.25));
        assert_eq!(moving, cover(&[(1.0, 0.0), (2.0, 0.25), (3.0, 0.5)]));
        assert_eq!(neighbor(&moving, 2.04, true), Some(3.0));
        assert_eq!(neighbor(&moving, 2.04, false), Some(1.0));
        assert_eq!(neighbor(&moving, 3.0, true), None);

        // Its left edge goes farther by as much wherever it is.
        resize(&mut moving, 1.5, [0.0, 0.5, 0.375, 0.25]);
        assert_eq!(moving.width, 0.375);
        assert_eq!(moving.at(1.0), (-0.125, 0.5));
        assert_eq!(moving.at(3.0), (0.375, 0.5));

        remove_place(&mut moving, 2.5);
        assert_eq!(moving.places.len(), 3);
        for second in [2.0, 3.0, 1.0] {
            remove_place(&mut moving, second);
        }
        assert_eq!(moving.places.len(), 1, "it has to be somewhere");
    }
}
