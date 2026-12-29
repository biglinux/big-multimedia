//! What lies over the picture of the open clip for a time: which there is, which
//! of it has its choices beside the picture, and when it shows.

use big_media_convert::Cut;
use big_media_data::i18n::i18n;
use big_video_converter::Edits;

use super::on_top;
use crate::video::ui::editor::Editor;
use crate::video::ui::editor::row::clip_pane::LONGEST_PHOTO;
use crate::video::ui::editor::row::clips::Start;
use crate::video::ui::editor::row::film::USUAL_SECONDS;
use crate::video::ui::editor::row::laid_bars::LaidSpan;
use crate::video::ui::editor::tools::side::LaidRow;
use crate::video::ui::marking::marks::Outcome;

/// The least it shows, in seconds.
pub const LEAST_SECONDS: f64 = 0.5;

/// Something over the picture, by its place among those of its kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Laid {
    Title(usize),
    Cover(usize),
    OnTop(usize),
}

/// What of its time follows the hand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grasp {
    Start,
    Stop,
    All,
}

/// What is done with whatever lies over the picture, of any kind.
#[derive(Debug)]
pub enum LaidAct {
    /// Have its choices beside the picture, and it in sight.
    Choose(Laid),
    /// The same, of this clip.
    ChooseIn(u64, Laid),
    /// Bring this of the chosen one to this second, as a person is told it.
    Time(Grasp, f64),
    /// The same, to this second of its file.
    TimeInFile(Grasp, f64),
    /// Take out the chosen one.
    Remove,
    /// From its choices to the tools.
    Leave,
}

/// All that lies over the picture with `edits`, what it is called and when it
/// shows, the uppermost first.
pub fn all_laid(edits: &Edits) -> Vec<(Laid, String, Cut)> {
    let titles = edits.titles.iter().enumerate();
    let titles = titles.map(|(place, title)| (Laid::Title(place), title.text.clone(), title.shown));
    let on_top = edits.on_top.iter().enumerate();
    let on_top = on_top.map(|(place, one)| (Laid::OnTop(place), on_top::name_of(one), one.shown));
    let covers = edits.covers.iter().enumerate().map(|(place, cover)| {
        let name = if cover.is_blur {
            i18n("Blurred Part")
        } else {
            i18n("Covered Part")
        };
        (Laid::Cover(place), name, cover.shown)
    });
    titles.chain(on_top).chain(covers).collect()
}

/// When `laid` shows with `edits`, if there is such a one.
fn time_of(edits: &mut Edits, laid: Laid) -> Option<&mut Cut> {
    match laid {
        Laid::Title(place) => edits.titles.get_mut(place).map(|one| &mut one.shown),
        Laid::Cover(place) => edits.covers.get_mut(place).map(|one| &mut one.shown),
        Laid::OnTop(place) => edits.on_top.get_mut(place).map(|one| &mut one.shown),
    }
}

/// Have `shown` start or end at this second, and last for a while all the same.
pub fn set_start(shown: &mut Cut, second: f64) {
    shown.start = second.min(shown.stop - LEAST_SECONDS).max(0.0);
}

pub fn set_stop(shown: &mut Cut, second: f64) {
    shown.stop = second.max(shown.start + LEAST_SECONDS);
}

impl Editor {
    /// Show what lies over the picture at its second.
    pub fn show_laid(&mut self) {
        self.show_titles();
        self.show_covers();
        self.show_on_top();
    }

    /// Say beside the picture what lies over it, and what the chosen one is.
    pub fn list_laid(&mut self) {
        let mut edits = self.marking.marks.edits();
        self.chosen = self
            .chosen
            .filter(|laid| time_of(&mut edits, *laid).is_some());
        self.show_laid();
        let laid = all_laid(&edits).into_iter();
        let rows = laid.map(|(laid, name, shown)| LaidRow {
            laid,
            name,
            time: self.told(shown),
        });
        let rows = rows.collect();
        match self.chosen {
            Some(Laid::Title(place)) => {
                let title = &edits.titles[place];
                self.side.title.show(title, self.told(title.shown));
            }
            Some(Laid::Cover(place)) => {
                let cover = &edits.covers[place];
                self.side.cover.show(cover, self.told(cover.shown));
            }
            Some(Laid::OnTop(place)) => self.show_on_top_pane(place),
            None => {}
        }
        self.side.show_laid(rows);
        self.side.show_chosen(self.chosen);
        self.show_strip_of_laid(&edits);
        self.show_timeline();
    }

    /// Show over the graph of the open clip when what lies over it shows.
    fn show_strip_of_laid(&self, edits: &Edits) {
        let clip = self.film.open().id;
        let spans = all_laid(edits).into_iter().map(|(laid, name, shown)| {
            let time = (shown.start, shown.stop);
            LaidSpan {
                clip,
                laid,
                name,
                time,
            }
        });
        let chosen = self.chosen.map(|chosen| (clip, chosen));
        self.laid_strip.show(spans.collect(), chosen);
    }

    pub fn change_laid(&mut self, act: LaidAct) {
        match act {
            LaidAct::Choose(laid) => {
                self.finish_rows();
                self.choose_laid(laid);
                if let Some(shown) = time_of(&mut self.marking.marks.edits(), laid) {
                    self.go_to_shown(*shown);
                }
            }
            LaidAct::ChooseIn(clip, laid) => self.choose_laid_in(clip, laid),
            LaidAct::Time(grasp, told) => {
                self.take_rows();
                self.time_laid(grasp, told);
            }
            LaidAct::TimeInFile(grasp, second) => {
                self.take_rows();
                self.time_laid_in_file(grasp, second);
            }
            LaidAct::Remove => {
                self.take_rows();
                self.remove_laid();
            }
            LaidAct::Leave => {
                self.take_rows();
                self.leave_laid();
            }
        }
    }

    /// Open the clip first where another one is.
    pub fn choose_laid_in(&mut self, clip: u64, laid: Laid) {
        let Some(place) = self.film.find(clip) else {
            return;
        };
        if place == self.film.place() && self.is_loaded {
            self.change_laid(LaidAct::Choose(laid));
            return;
        }
        let mut edits = self.film.edits(place, &self.marking.marks);
        let start = time_of(&mut edits, laid).map_or(0.0, |shown| shown.start);
        self.turn_to(place, Start::File(start));
        self.choosing = Some(laid);
    }

    fn time_laid(&mut self, grasp: Grasp, second: f64) {
        let Some(shown) = self.chosen_time() else {
            return;
        };
        match grasp {
            Grasp::Start | Grasp::Stop => self.time_laid_in_file(grasp, self.untold(second)),
            Grasp::All => {
                let (from, until) = self.told(shown);
                let place = self.film.place();
                let first = self.film.seconds_before(place, &self.marking.marks);
                let last = first + self.film.seconds(place, &self.marking.marks);
                let start = second.min(last - (until - from)).max(first);
                let shown = Cut {
                    start: self.untold(start),
                    stop: self.untold(start + until - from),
                };
                self.set_time(grasp, shown);
            }
        }
    }

    fn time_laid_in_file(&mut self, grasp: Grasp, second: f64) {
        let Some(mut shown) = self.chosen_time() else {
            return;
        };
        let duration = self.marking.marks.duration();
        match grasp {
            Grasp::Start => set_start(&mut shown, second),
            Grasp::Stop => set_stop(&mut shown, second.min(duration)),
            Grasp::All => {
                let seconds = shown.stop - shown.start;
                shown.start = second.min(duration - seconds).max(0.0);
                shown.stop = shown.start + seconds;
            }
        }
        self.set_time(grasp, shown);
    }

    fn chosen_time(&self) -> Option<Cut> {
        time_of(&mut self.marking.marks.edits(), self.chosen?).copied()
    }

    /// Have the chosen one show at `shown`, brought there by `grasp`.
    fn set_time(&mut self, grasp: Grasp, shown: Cut) {
        let Some(laid) = self.chosen else {
            return;
        };
        let level = match grasp {
            Grasp::Start => "laid-start",
            Grasp::Stop => "laid-end",
            Grasp::All => "laid-time",
        };
        self.marking.marks.edit(Some(level), |edits| {
            if let Some(time) = time_of(edits, laid) {
                *time = shown;
            }
        });
        self.show_edits();
    }

    fn remove_laid(&mut self) {
        let Some(laid) = self.chosen.take() else {
            return;
        };
        self.marking.marks.edit(None, |edits| match laid {
            Laid::Title(place) => _ = edits.titles.remove(place),
            Laid::Cover(place) => _ = edits.covers.remove(place),
            Laid::OnTop(place) => _ = edits.on_top.remove(place),
        });
        self.show_edits();
        self.side.focus_laid();
    }

    /// Put the choices of `laid` beside the picture.
    pub fn choose_laid(&mut self, laid: Laid) {
        self.leave_tool();
        self.side.show_music(false);
        self.marking.marks.end_step();
        self.chosen = Some(laid);
        self.list_laid();
        self.widgets.split.set_show_sidebar(true);
    }

    /// Back to the tools.
    pub fn leave_laid(&mut self) {
        self.chosen = None;
        self.list_laid();
        self.side.focus_laid();
    }

    /// The second of its file that the open clip shows.
    pub fn second_of_file(&self) -> f64 {
        if let Some(photo) = &self.photo {
            return photo.second();
        }
        let position = self.mpv().map_or(0.0, |mpv| mpv.get_position());
        self.marking.heading_to(position)
    }

    /// The time of what begins now and lasts `seconds`, where there are as many.
    /// Over a photo it is however long that is shown.
    pub fn lasting(&self, seconds: f64) -> Cut {
        if self.photo.is_some() {
            return Cut {
                start: 0.0,
                stop: LONGEST_PHOTO,
            };
        }
        let position = self.second_of_file();
        match self.marking.marks.left() {
            Some(left) => lasting_in(&left, position, seconds),
            None => Cut {
                start: position,
                stop: position + LEAST_SECONDS,
            },
        }
    }

    /// The ends of `shown` as a person is told them: seconds of the whole video,
    /// where it has several clips.
    pub fn told(&self, shown: Cut) -> (f64, f64) {
        if self.is_film() {
            self.told_in(self.film.place(), shown)
        } else {
            (shown.start, shown.stop)
        }
    }

    /// The seconds of the whole video in which `shown`, of the clip at `place`,
    /// is.
    pub fn told_in(&self, place: usize, shown: Cut) -> (f64, f64) {
        let marks = &self.marking.marks;
        let (before, seconds) = (
            self.film.seconds_before(place, marks),
            self.film.seconds(place, marks),
        );
        let left = self.film.left_of(place, marks);
        let told = |second: f64| {
            let second = left.as_ref().map_or(second, |left| left.elapsed(second));
            before + second.min(seconds)
        };
        (told(shown.start), told(shown.stop))
    }

    /// The second of the file of the open clip that is `told` so.
    pub fn untold(&self, told: f64) -> f64 {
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

    /// Go to the start of `shown`, unless the position is already inside it.
    pub fn go_to_shown(&mut self, shown: Cut) {
        if !(shown.start..shown.stop).contains(&self.second_of_file()) {
            self.go_to_in_file(shown.start);
        }
    }

    /// Go to this second of the file of the open clip.
    pub fn go_to_in_file(&mut self, second: f64) {
        if self.shows_cards() {
            let left = self.marking.marks.left();
            let left = left.filter(|_| self.photo.is_none());
            self.go_to_in_clip(left.map_or(second, |left| left.elapsed(second)));
        } else {
            let mpv = self.mpv();
            self.marking.seek(second, mpv.as_deref());
        }
        self.show_laid();
    }
}

/// `seconds` of what is `left` of a video from its second `position`. At its end they
/// are the last ones, so what is added there is seen.
fn lasting_in(left: &Outcome, position: f64, seconds: f64) -> Cut {
    let all = left.seconds();
    let elapsed = left.elapsed(position);
    let begin = if all - elapsed < LEAST_SECONDS {
        (all - seconds.min(USUAL_SECONDS)).max(0.0)
    } else {
        elapsed
    };
    let start = left.position(begin);
    Cut {
        start,
        stop: left.position(begin + seconds).max(start + LEAST_SECONDS),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_added_at_end_is_visible() {
        let whole = Outcome::of(vec![(0.0, 60.0)]).expect("whole");
        let cut = Outcome::of(vec![(0.0, 20.0), (30.0, 50.0)]).expect("cut");
        for (left, position, seconds, expected) in [
            (&whole, 10.0, 5.0, (10.0, 15.0)),
            (&whole, 58.0, 5.0, (58.0, 60.0)),
            (&whole, 60.0, 5.0, (55.0, 60.0)),
            (&whole, 60.0, f64::INFINITY, (55.0, 60.0)),
            // What was cut out takes none of its time.
            (&cut, 18.0, 5.0, (18.0, 33.0)),
            (&cut, 50.0, 5.0, (45.0, 50.0)),
            (&cut, 60.0, 5.0, (45.0, 50.0)),
        ] {
            let shown = lasting_in(left, position, seconds);
            assert_eq!((shown.start, shown.stop), expected, "at {position}");
        }
    }
}
