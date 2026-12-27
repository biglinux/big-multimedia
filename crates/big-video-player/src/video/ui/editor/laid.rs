//! What lies over the picture of the open clip for a time: which there is, which
//! of it has its choices beside the picture, and when it shows.

use big_media_convert::Cut;

use super::Editor;
use super::clip_pane::LONGEST_PHOTO;
use super::on_top;
use super::side::LaidRow;
use crate::i18n::i18n;

/// The least it shows, in seconds.
pub(super) const LEAST_SECONDS: f64 = 0.5;

/// Something over the picture, by its place among those of its kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Laid {
    Title(usize),
    Cover(usize),
    OnTop(usize),
}

/// Have `shown` start or end at this second, and last for a while all the same.
pub(super) fn set_start(shown: &mut Cut, second: f64) {
    shown.start = second.min(shown.stop - LEAST_SECONDS).max(0.0);
}

pub(super) fn set_stop(shown: &mut Cut, second: f64) {
    shown.stop = second.max(shown.start + LEAST_SECONDS);
}

impl Editor {
    /// Show what lies over the picture at its second.
    pub(super) fn show_laid(&mut self) {
        self.show_titles();
        self.show_covers();
        self.show_on_top();
    }

    /// Say beside the picture what lies over it, and what the chosen one is.
    pub(super) fn list_laid(&mut self) {
        let marks = &self.marking.marks;
        let (titles, covers) = (marks.titles(), marks.covers());
        self.chosen = self.chosen.filter(|chosen| match *chosen {
            Laid::Title(place) => place < titles.len(),
            Laid::Cover(place) => place < covers.len(),
            Laid::OnTop(place) => place < marks.on_top().len(),
        });
        self.show_laid();
        let marks = &self.marking.marks;
        let (titles, covers) = (marks.titles(), marks.covers());
        let title_rows = titles.iter().enumerate().map(|(place, title)| LaidRow {
            laid: Laid::Title(place),
            name: title.text.clone(),
            time: self.told(title.shown),
        });
        let cover_rows = covers.iter().enumerate().map(|(place, cover)| LaidRow {
            laid: Laid::Cover(place),
            name: if cover.is_blur {
                i18n("Blurred Part")
            } else {
                i18n("Covered Part")
            },
            time: self.told(cover.shown),
        });
        let on_top_rows = marks
            .on_top()
            .iter()
            .enumerate()
            .map(|(place, one)| LaidRow {
                laid: Laid::OnTop(place),
                name: on_top::name_of(one),
                time: self.told(one.shown),
            });
        let rows = title_rows.chain(on_top_rows).chain(cover_rows).collect();
        match self.chosen {
            Some(Laid::Title(place)) => {
                let title = &titles[place];
                self.side.title.show(title, self.told(title.shown));
            }
            Some(Laid::Cover(place)) => {
                let cover = &covers[place];
                self.side.cover.show(cover, self.told(cover.shown));
            }
            Some(Laid::OnTop(place)) => self.show_on_top_pane(place),
            None => {}
        }
        self.side.show_laid(rows);
        self.side.show_chosen(self.chosen);
    }

    /// Put the choices of `laid` beside the picture.
    pub(super) fn choose_laid(&mut self, laid: Laid) {
        self.leave_tool();
        self.side.show_music(false);
        self.marking.marks.end_step();
        self.chosen = Some(laid);
        self.list_laid();
        self.parts.split.set_show_sidebar(true);
    }

    /// Back to the tools.
    pub(super) fn leave_laid(&mut self) {
        self.chosen = None;
        self.list_laid();
        self.side.focus_laid();
    }

    /// The second of its file that the open clip shows.
    pub(super) fn second_of_file(&self) -> f64 {
        if let Some(photo) = &self.photo {
            return photo.second();
        }
        let position = self.mpv().map_or(0.0, |mpv| mpv.get_position());
        self.marking.heading_to(position)
    }

    /// The time of what begins now and lasts `seconds`, where there are as many.
    /// Over a photo it is however long that is shown.
    pub(super) fn lasting(&self, seconds: f64) -> Cut {
        if self.photo.is_some() {
            return Cut {
                start: 0.0,
                stop: LONGEST_PHOTO,
            };
        }
        let duration = self.marking.marks.duration();
        let start = self.second_of_file().min(duration - LEAST_SECONDS).max(0.0);
        let stop = (start + seconds).min(duration);
        Cut {
            start,
            stop: stop.max(start + LEAST_SECONDS),
        }
    }

    /// The ends of `shown` as a person is told them: seconds of the whole video,
    /// where it has several clips.
    pub(super) fn told(&self, shown: Cut) -> (f64, f64) {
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
    pub(super) fn untold(&self, told: f64) -> f64 {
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

    /// Go to where `shown` begins, unless its time is now.
    pub(super) fn go_to_shown(&mut self, shown: Cut) {
        if !(shown.start..shown.stop).contains(&self.second_of_file()) {
            self.go_to_in_file(shown.start);
        }
    }

    /// Go to this second of the file of the open clip.
    pub(super) fn go_to_in_file(&mut self, second: f64) {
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
