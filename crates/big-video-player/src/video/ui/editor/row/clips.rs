//! The editor's part for a video made of several files: opening one after the
//! other, watching them as one, and putting them in order.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use adw::prelude::*;
use big_converter_ui::{not_added, tell};
use big_media_app::files::file_name;
use big_media_convert::{Error, Fill};
use big_media_data::i18n::{i18n, ni18n};
use big_media_engines::media_files::is_audio_file;
use big_media_runtime::player::mpv_backend::{MpvBackend, TargetSource};
use big_media_widgets::time::playback_time;
use big_video_converter::{Edits, Shape, title};

use super::cards::CardView;
use super::clip_pane::ClipShown;
use super::film::{Clip, Film};
use super::photo_clock::PhotoClock;
use crate::video::ui::editor::adding::files::FileRead;
use crate::video::ui::editor::adding::pick_dialog::{Wanted, pick};
use crate::video::ui::editor::over_picture::overlay_selection::all_laid;
use crate::video::ui::editor::{Editor, Input, NO_NEWS};
use crate::video::ui::marking::marks::{GoOn, Marks};
use crate::video::ui::marking::pictures::Changed;
use crate::video::ui::video_shell::cutting::CutAction;
use crate::video::ui::video_shell::dialogs::video_still;
use crate::video::ui::video_shell::playback::toggle_play;

/// How often a photo's time is told: as often as mpv tells that of a video.
const TOLD: Duration = Duration::from_millis(100);
/// mpv draws a picture this long after it was told of it.
const DRAWN: Duration = Duration::from_millis(80);
/// How often what is beside the picture follows it.
const FOLLOWED: Duration = Duration::from_millis(250);
/// Files named in one message.
const MOST_NAMED: usize = 5;

/// Where to start in a clip.
#[derive(Clone, Copy, Debug)]
pub enum Start {
    /// At this second of its file.
    File(f64),
    /// At this second of what its marks leave of it.
    Left(f64),
}

/// Files that join the video together once all of them were read.
#[derive(Debug, Default)]
pub struct Adding {
    clips: Vec<u64>,
    /// A person gave them their order.
    is_ordered: bool,
    waiting: usize,
    /// Heard with the video that begins.
    song: Option<PathBuf>,
    refused: Vec<(String, String)>,
}

impl Editor {
    /// Whether it is made of more than one video.
    pub fn is_film(&self) -> bool {
        self.film.len() > 1 || self.film.is_photo(0)
    }

    /// The row of clips is under the picture, which shows the whole video.
    pub fn shows_cards(&self) -> bool {
        self.is_film() && !self.is_marking
    }

    /// Open the clip at `place`. Playback goes on there if it was going on.
    pub fn turn_to(&mut self, place: usize, start: Start) {
        self.finish_rows();
        if self.is_loaded {
            self.cover_picture();
        }
        self.put_clip_away();
        self.film.turn_to(place, &mut self.marking.marks);
        self.start = start;
        self.is_marking &= !self.film.is_photo(place);
        self.load_clip();
    }

    /// Be done with what is open: nothing of it can change from here on.
    pub fn put_clip_away(&mut self) {
        self.leave_tool();
        self.chosen = None;
        self.choosing = None;
        self.grasped = None;
        self.is_loaded = false;
        self.is_ended = false;
        self.borderless = None;
        self.photo = None;
        self.playing.clear();
        self.widgets.on_top.take_in(Vec::new());
        self.ticking.cancel();
        self.revealing.cancel();
        self.pauses.turn_to(None);
        self.marking.close();
    }

    /// Forget all that is of the video shown until now, which the list has.
    pub fn films_over(&mut self) {
        self.put_clip_away();
        self.film = Film::default();
        self.bottom.near.timeline.start_over();
        self.reported = None;
        self.news = NO_NEWS;
        self.show_making_way();
        self.widgets.told.set_visible(false);
        self.hold_clip();
        self.song = None;
        self.side.show_music(false);
        self.files.clear();
        self.stills.clear();
        self.adding = None;
        self.is_marking = false;
        self.beside = None;
        self.widgets.beside.show(None);
        self.marking.marks = Marks::default();
        self.uncover_picture();
    }

    /// Have mpv load the open clip.
    pub fn load_clip(&mut self) {
        self.side.show(&Edits::NONE, None, false);
        if let Some(mpv) = self.mpv() {
            self.picture.clear(&mpv);
            if let Some(start) = self.screen.start.take() {
                start();
            }
            let path = big_media_engines::url::path_text(&self.film.open().path);
            mpv.load_file(&path, TargetSource::Person);
        }
        self.show_paused();
        self.show_film();
        self.show_steps();
    }

    /// Keep the last picture in sight while the next one comes up.
    fn cover_picture(&self) {
        let stage = &self.screen.overlay;
        let width = f64::from(stage.width() * stage.scale_factor());
        let still = video_still(stage, width);
        self.widgets.cover.set_visible(still.is_some());
        self.widgets.cover.set_paintable(still.as_ref());
    }

    fn uncover_picture(&self) {
        self.widgets.cover.set_visible(false);
        self.widgets.cover.set_paintable(gtk::gdk::Paintable::NONE);
    }

    /// Put the picture, `ratio` times as wide as high, into the shape of the
    /// video, or see all of it while it `is_cropping`.
    pub fn place_picture(&mut self, ratio: f64, is_cropping: bool, mpv: &MpvBackend) {
        let (marks, place) = (&self.marking.marks, self.film.place());
        let shape = self.film.shape(marks).filter(|_| !is_cropping);
        let is_whole = self.film.fill(place) == Fill::Whole && self.film.has_sides(place, marks);
        self.beside = shape.is_some_and(|_| is_whole).then_some(ratio);
        let is_covering = shape.is_some() && !is_whole;
        // In a place of its own shape too, or a line of black is left where that
        // is not a whole number of pixels.
        mpv.set_panscan(if self.beside.is_some() { 0.0 } else { 1.0 });
        let stage = shape.map(|shape| {
            let (width, height) = shape.size(1080);
            f64::from(width) / f64::from(height)
        });
        let stage = stage.unwrap_or(ratio);
        self.widgets.picture.set_ratio(stage as f32);
        let wide = ratio / stage;
        let (across, down) = if (wide > 1.0) == is_covering {
            (wide, 1.0)
        } else {
            (1.0, wide.recip())
        };
        let before = |length: f64| (1.0 - length) / 2.0;
        self.widgets
            .covers
            .place([before(across), before(down), across, down]);
        self.wait_for_picture();
    }

    /// Show the picture again, and what is beside it, once mpv drew it.
    pub fn wait_for_picture(&self) {
        let input = self.input.clone();
        self.revealing
            .arm(DRAWN, move || _ = input.send(Input::Reveal));
    }

    pub fn reveal(&mut self) {
        if self.marking.is_seeking() {
            self.wait_for_picture();
            return;
        }
        self.uncover_picture();
        self.widgets.beside.show(self.beside);
        self.refresh_beside();
    }

    /// Have what is beside the picture follow it while it plays.
    pub fn follow_beside(&mut self) {
        let is_due = self.beside_at.is_none_or(|at| at.elapsed() >= FOLLOWED);
        if self.is_playing && is_due && !self.revealing.is_pending() {
            self.refresh_beside();
        }
    }

    fn refresh_beside(&mut self) {
        self.beside_at = Some(Instant::now());
        self.widgets.beside.refresh(&self.screen.overlay);
    }

    /// Go to where the open clip starts, which `mpv` just loaded.
    pub fn begin(&mut self, mpv: &MpvBackend) {
        let left = self.marking.marks.left();
        let start = match (self.start, left) {
            (Start::Left(second), Some(left)) => left.position(second),
            (Start::File(second) | Start::Left(second), _) => {
                second.min(self.marking.marks.duration())
            }
        };
        if self.film.is_photo(self.film.place()) {
            self.photo = Some(PhotoClock::at(start, self.is_playing));
            self.tick();
        } else if start > 0.0 {
            self.marking.seek(start, Some(mpv));
        }
        self.show_time();
        self.show_laid();
    }

    /// The second of the whole video that is shown.
    pub fn second(&self) -> f64 {
        let marks = &self.marking.marks;
        let before = self.film.seconds_before(self.film.place(), marks);
        before + self.second_of_clip()
    }

    /// The second shown of what is left of the open clip.
    fn second_of_clip(&self) -> f64 {
        if let Some(photo) = &self.photo {
            return photo.second();
        }
        if !self.is_loaded {
            return match self.start {
                Start::File(_) => 0.0,
                Start::Left(second) => second,
            };
        }
        let position = self.second_of_file();
        let left = self.marking.marks.left();
        left.map_or(position, |left| left.elapsed(position))
    }

    /// How long the whole video is.
    pub fn total(&self) -> f64 {
        self.film
            .seconds_before(self.film.len(), &self.marking.marks)
    }

    pub fn show_time(&mut self) {
        self.follow_song();
        if !self.shows_cards() {
            return;
        }
        let second = self.second();
        self.bottom.transport.set_time(second, self.total());
        if self.bottom.is_near() {
            let timeline = &self.bottom.near.timeline;
            timeline.set_position(second, self.is_playing);
        } else {
            let place = self.film.place();
            let seconds = self.film.seconds(place, &self.marking.marks);
            let share = if seconds > 0.0 {
                self.second_of_clip() / seconds
            } else {
                0.0
            };
            self.bottom.cards.show_time(place, share);
        }
    }

    /// Follow a photo, which mpv has no time for.
    pub fn tick(&mut self) {
        let Some(photo) = &mut self.photo else {
            return;
        };
        photo.run(self.is_playing);
        let left = self.film.seconds(self.film.place(), &self.marking.marks) - photo.second();
        if self.is_playing && left <= 0.0 {
            self.clip_over();
            return;
        }
        if self.is_playing {
            let input = self.input.clone();
            let wait = TOLD.min(Duration::from_secs_f64(left));
            self.ticking.arm(wait, move || _ = input.send(Input::Tick));
        }
        self.show_time();
        self.show_laid();
    }

    /// Follow the video that plays as part of the whole, where `position` is:
    /// what its marks leave out is not shown.
    pub fn follow_film(&mut self, position: f64, mpv: &MpvBackend) {
        if self.marking.is_seeking() {
            return;
        }
        if let Some(left) = self.marking.marks.left().filter(|_| self.is_playing) {
            match left.go_on(position) {
                GoOn::Play => {
                    if let Some(end) = left.piece_end(position) {
                        self.marking
                            .wait_for_piece_end((end - position) / mpv.get_speed());
                    }
                }
                GoOn::Skip(time) => self.marking.seek(time, Some(mpv)),
                GoOn::End => {
                    self.clip_over();
                    return;
                }
            }
        }
        self.show_time();
    }

    /// The open clip played to its end: the next one follows.
    pub fn clip_over(&mut self) {
        let next = self.film.place() + 1;
        if next < self.film.len() {
            self.turn_to(next, Start::Left(0.0));
            return;
        }
        self.is_ended = true;
        if let Some(mpv) = self.mpv() {
            mpv.pause();
        }
        self.show_paused();
    }

    /// Do what `action` asks while the whole video is shown. Returns whether
    /// that is all there is to do.
    pub fn cut_film(&mut self, action: &CutAction) -> bool {
        let Some(mpv) = self.mpv() else {
            return true;
        };
        match action {
            CutAction::TogglePlay if self.is_ended => {
                self.turn_to(0, Start::Left(0.0));
                mpv.play();
            }
            CutAction::TogglePlay => toggle_play(&mpv),
            CutAction::Reached => self.follow_film(mpv.get_position(), &mpv),
            CutAction::Seek(time) => self.go_to(*time),
            CutAction::SeekBy(seconds) => {
                self.go_to(self.second() + seconds);
                self.bottom.transport.tell_time();
            }
            CutAction::Neighbor { forward } => {
                if let Some(place) = self.film.beside(*forward) {
                    self.turn_to(place, Start::Left(0.0));
                    self.bottom.transport.tell_time();
                }
            }
            CutAction::Begin | CutAction::Finish | CutAction::Mark
                if self.is_loaded && self.photo.is_none() =>
            {
                self.show_parts(true);
                return false;
            }
            CutAction::Unmark => self.arrange(Input::RemoveOpen),
            CutAction::Frame { .. } => {
                self.bottom.transport.tell_time();
                return self.photo.is_some();
            }
            CutAction::Escape => return false,
            _ => {}
        }
        true
    }

    /// Go to this second of the whole video.
    fn go_to(&mut self, second: f64) {
        let marks = &self.marking.marks;
        let (place, second) = self.film.at(second, marks);
        if place == self.film.place() {
            self.go_to_in_clip(second);
        } else {
            self.turn_to(place, Start::Left(second));
        }
    }

    pub fn go_to_in_clip(&mut self, second: f64) {
        self.is_ended = false;
        if !self.is_loaded {
            self.start = Start::Left(second);
        } else if let Some(photo) = &mut self.photo {
            *photo = PhotoClock::at(second, self.is_playing);
            self.tick();
        } else if let (Some(left), Some(mpv)) = (self.marking.marks.left(), self.mpv()) {
            self.marking.seek(left.position(second), Some(&mpv));
        }
        self.show_paused();
        self.show_time();
    }

    /// Show the parts of the open clip under the picture, or the row again.
    pub fn show_parts(&mut self, is_marking: bool) {
        self.is_marking = is_marking;
        self.is_ended = self.mpv().is_some_and(|mpv| mpv.eof_reached());
        self.show_paused();
        self.show_bottom();
        if !is_marking {
            self.bottom.focus();
        }
        self.show_film();
    }

    /// Have under the picture what goes with what is open.
    pub fn show_bottom(&mut self) {
        let name = self.film.name(self.film.place());
        let had_focus = self.bottom.show(&name, self.is_film(), self.is_marking);
        self.marking.tray.set_one_of_several(self.is_film());
        let is_open = self.marking.is_open();
        let wants_tray = self.is_loaded && !self.shows_cards() && self.photo.is_none();
        if !wants_tray && is_open {
            self.marking.close();
        } else if wants_tray && !is_open && self.marking.marks.duration() > 0.0 {
            let mpv = self.mpv();
            let position = mpv.as_ref().map_or(0.0, |mpv| mpv.get_position());
            let position = self.marking.heading_to(position);
            self.marking.open(&self.film.open().path, mpv.as_deref());
            self.marking.tray.measure_names();
            self.marking.show(position);
            self.fit_tray();
        }
        if had_focus {
            self.marking.tray.focus_step();
        }
        self.show_strip();
    }

    /// Show the open clip's changes in the pictures of the tray.
    pub fn show_strip(&self) {
        let source = self.film.open().source.as_ref();
        let changes = self.marking.marks.changes();
        let changed = source.map(|source| Changed::by(changes, source.size()));
        self.marking.tray.show_changed(changed);
    }

    /// Show what the video is called, by the person or as the first of its files.
    pub fn show_title(&self) {
        let count = self.film.len();
        if count > 0 {
            let name = self.news.name.clone();
            let name = name.unwrap_or_else(|| title(&self.film.clip(0).path, count - 1));
            self.widgets.title.set_label(&name);
        }
    }

    /// Show the clips, how they are arranged and which one is open.
    pub fn show_film(&mut self) {
        let (count, place) = (self.film.len(), self.film.place());
        if count == 0 {
            return;
        }
        self.show_bottom();
        let is_film = self.is_film();
        let marks = &self.marking.marks;
        let clips = (0..count).map(|place| {
            let kept = self.film.edits(place, marks).cuts;
            (self.film.clip(place), kept)
        });
        self.files.ask(clips, is_film);
        self.show_title();
        self.side.show_song(self.film.music(), self.total());
        let shape = self.film.shape(marks);
        let is_photo = self.film.is_photo(place);
        let photos = (0..count).filter(|place| self.film.is_photo(*place));
        self.side.show_clip(
            &ClipShown {
                place,
                count,
                is_known: self.film.open().source.is_some(),
                seconds: is_photo.then(|| self.film.seconds(place, marks)),
                has_photos: is_photo && photos.count() > 1,
                fill: self
                    .film
                    .has_sides(place, marks)
                    .then(|| self.film.fill(place)),
            },
            is_film,
            shape,
        );
        self.side.name(&self.film.name(place), &self.line_of(place));
        self.root.action_set_enabled("win.clear-clip", is_film);
        self.root.action_set_enabled("win.clear", !is_film);
        let Some(shape) = shape.filter(|_| is_film) else {
            return;
        };
        self.bottom.transport.show(is_photo, Some(shape));
        let laid = (0..count).map(|place| self.shares_laid(place, &self.film.edits(place, marks)));
        let laid: Vec<_> = laid.collect();
        let views: Vec<_> = (0..count)
            .zip(laid)
            .map(|(place, laid)| {
                let clip = self.film.clip(place);
                let edits = self.film.edits(place, marks);
                CardView {
                    id: clip.id,
                    name: self.film.name(place),
                    is_photo: self.film.is_photo(place),
                    seconds: self.film.seconds(place, marks),
                    is_empty: self.film.leaves_nothing(place, marks),
                    picture: self.files.picture(clip, &edits),
                    has_title: !edits.titles.is_empty(),
                    laid,
                    is_covering: self.film.fill(place) == Fill::Covering
                        || !self.film.has_sides(place, marks),
                }
            })
            .collect();
        self.bottom.cards.show(&views, place, shape);
        self.show_timeline();
        self.bottom.show_song(self.film.music(), self.total());
        self.show_time();
    }

    /// When something lies over the clip at `place` with `edits`, in shares of
    /// what is left of it.
    fn shares_laid(&self, place: usize, edits: &Edits) -> Vec<(f64, f64)> {
        let marks = &self.marking.marks;
        let (before, seconds) = (
            self.film.seconds_before(place, marks),
            self.film.seconds(place, marks),
        );
        if seconds <= 0.0 {
            return Vec::new();
        }
        let laid = all_laid(edits).into_iter().map(|(_, _, shown)| {
            let (from, until) = self.told_in(place, shown);
            ((from - before) / seconds, (until - before) / seconds)
        });
        laid.collect()
    }

    /// What there is to say of the clip at `place` under its name.
    fn line_of(&self, place: usize) -> String {
        let is_photo = self.film.is_photo(place);
        let made = self.files.made(self.film.clip(place).id);
        // The date as this language writes it.
        let made = made.and_then(|made| made.format("%x, %H:%M").ok());
        if let Some(made) = made.filter(|_| self.is_film()) {
            let told = if is_photo {
                i18n("Photo of {date}")
            } else {
                i18n("Video of {date}")
            };
            return told.replace("{date}", &made);
        }
        let source = self.film.clip(place).source.as_ref();
        let known = source.and_then(|source| source.seconds());
        let duration = self.marking.marks.duration();
        let seconds = Some(duration).filter(|seconds| self.is_loaded && *seconds > 0.0);
        let seconds = seconds.or(known);
        if is_photo {
            i18n("Photo")
        } else {
            seconds.map_or_else(String::new, playback_time)
        }
    }

    /// Do what is asked of the clips.
    pub fn arrange(&mut self, message: Input) {
        self.finish_rows();
        let place = self.film.place();
        let marks = &mut self.marking.marks;
        let mut moved = None;
        match message {
            Input::MoveClip(id, to) => {
                if let Some(from) = self.film.find(id) {
                    self.film.move_to(from, to, marks);
                    moved = Some(to);
                }
            }
            Input::MoveOpen { is_after } => {
                if let Some(to) = self.film.beside(is_after) {
                    self.film.move_to(place, to, marks);
                    moved = Some(to);
                }
            }
            Input::RemoveClip(id) => {
                if let Some(place) = self.film.find(id) {
                    self.remove(place);
                    return;
                }
            }
            Input::RemoveOpen => {
                self.remove(place);
                return;
            }
            Input::ShowFor(seconds) => {
                self.film.show_for(seconds, Some(place), marks);
                self.tick();
            }
            Input::ShowAllFor => {
                let seconds = self.film.seconds(place, marks);
                self.film.show_for(seconds, None, marks);
            }
            Input::Fill(fill) => self.film.set_fill(place, fill, marks),
            Input::Form(shape) => self.set_shape(shape),
            _ => {}
        }
        self.arranged();
        if let Some(place) = moved {
            let told = i18n("Place {place} of {count}")
                .replace("{place}", &(place + 1).to_string())
                .replace("{count}", &self.film.len().to_string());
            self.announce(&told);
        }
    }

    fn set_shape(&mut self, shape: Option<Shape>) {
        let marks = &mut self.marking.marks;
        // One that has to have a shape does not change by choosing it.
        if self.film.shape(marks) != shape {
            self.film.set_shape(shape, marks);
        }
    }

    fn remove(&mut self, place: usize) {
        if self.film.len() == 1 {
            return;
        }
        let open = self.film.place();
        let had_focus = self.bottom.has_focus();
        let told = i18n("“{name}” left the video").replace("{name}", &self.film.name(place));
        self.film.remove(place, &mut self.marking.marks);
        if place == open {
            let place = place.min(self.film.len() - 1);
            self.turn_to(place, Start::Left(0.0));
        }
        self.arranged();
        if had_focus && self.shows_cards() {
            self.bottom.focus();
        }
        self.announce(&told);
    }

    pub fn arranged(&mut self) {
        self.show_song();
        self.show_film();
        let has_others = self.film.len() > 1;
        let open = self.side.open();
        let is_other_tool = open.is_some_and(|open| !open.is_made_for(has_others));
        match self.mpv().filter(|_| is_other_tool && self.is_loaded) {
            Some(mpv) => self.show_other_edits(&mpv),
            None => self.show_edits(),
        }
        self.show_steps();
        let held = RootExt::focus(&self.root);
        if held.is_none_or(|held| !held.is_mapped()) {
            if self.shows_cards() {
                self.bottom.focus();
            } else {
                self.marking.tray.focus_step();
            }
        }
    }

    /// Open the clip `id`, or go to where it is this far through where it is
    /// open already.
    pub fn choose_clip(&mut self, id: u64, share: Option<f64>) {
        let Some(place) = self.film.find(id) else {
            return;
        };
        self.side.show_music(false);
        self.chosen = None;
        self.list_laid();
        // Playing, it would go on to the next one, away from the one chosen.
        if let Some(mpv) = self.mpv() {
            mpv.pause();
        }
        if place != self.film.place() || !self.is_loaded {
            self.turn_to(place, Start::Left(0.0));
        } else if let Some(share) = share {
            let seconds = self.film.seconds(place, &self.marking.marks);
            self.go_to_in_clip(share * seconds);
        }
    }

    pub fn choose_files(&mut self) {
        if self.is_picking() {
            return;
        }
        let near = (self.film.len() > 0).then(|| self.film.open().path.parent());
        self.picking = Some(pick(
            &self.root,
            near.flatten(),
            Wanted::PhotosAndVideos,
            &self.input,
        ));
    }

    pub fn is_picking(&self) -> bool {
        let open = self.picking.as_ref();
        open.is_some_and(|open| open.upgrade().is_some())
    }

    /// Read the files at `paths` to put them into the video, in that order or
    /// else in the one they were made. A song among them becomes its music.
    pub fn add(&mut self, paths: Vec<PathBuf>, is_ordered: bool) {
        if paths.is_empty() {
            return;
        }
        let is_first = self.film.len() == 0;
        if is_first {
            self.start_page.wait();
        }
        let (songs, paths): (Vec<_>, Vec<_>) = paths
            .into_iter()
            .partition(|path| is_audio_file(&path.to_string_lossy()));
        let ids: Vec<_> = self.ids.by_ref().take(paths.len()).collect();
        for (id, path) in ids.iter().zip(&paths) {
            self.film.expect(*id, path);
        }
        let added = ids.iter().filter_map(|id| self.film.expected(*id));
        let added = added.map(|clip| (clip, Vec::new()));
        // A new video has its pictures once it is open.
        self.files.ask(added, !is_first);
        let adding = self.adding.get_or_insert_default();
        adding.is_ordered |= is_ordered;
        adding.waiting += ids.len();
        adding.clips.extend(ids);
        if let [song] = songs.as_slice() {
            if is_first {
                adding.song = Some(song.clone());
            } else {
                self.read_music(song.clone());
            }
        } else {
            let refused = songs
                .iter()
                .map(|song| (file_name(song), i18n("A video has only one song.")));
            adding.refused.extend(refused);
        }
        self.end_adding();
        self.show_saved();
    }

    /// Take what was read of the clip `id`.
    pub fn read(&mut self, id: u64, read: Result<FileRead, Error>) {
        let is_new = self.film.find(id).is_none();
        let problem = match read {
            Ok(read) => {
                if !self.film.read(id, std::sync::Arc::clone(&read.source)) {
                    return;
                }
                self.files.keep(id, read);
                None
            }
            Err(error) => Some(error.to_string()),
        };
        if is_new {
            self.read_of_added(id, problem);
            return;
        }
        // Until now it was taken for a video.
        let place = self.film.place();
        if self.is_loaded && self.photo.is_none() && self.film.is_photo(place) {
            if let Some(mpv) = self.mpv() {
                self.begin(&mpv);
            }
            self.show_edits();
        } else if self.is_loaded && id == self.film.open().id && self.heard_track.is_none() {
            // Only its file tells which sounds there are to choose from.
            if let Some(mpv) = self.mpv() {
                self.show_other_edits(&mpv);
            }
        }
        self.show_film();
        self.show_steps();
    }

    fn read_of_added(&mut self, id: u64, problem: Option<String>) {
        let Some(adding) = self
            .adding
            .as_mut()
            .filter(|adding| adding.clips.contains(&id))
        else {
            return;
        };
        adding.waiting -= 1;
        if let Some(problem) = problem {
            adding.clips.retain(|clip| *clip != id);
            let name = self.film.expected(id).map(Clip::name);
            adding.refused.push((name.unwrap_or_default(), problem));
        }
        self.end_adding();
    }

    /// Put what was added into the video once all of it was read.
    fn end_adding(&mut self) {
        let Some(Adding {
            mut clips,
            is_ordered,
            song,
            mut refused,
            ..
        }) = self.adding.take_if(|adding| adding.waiting == 0)
        else {
            return;
        };
        if !is_ordered {
            clips.sort_by_cached_key(|id| {
                let name = self.film.expected(*id).map(Clip::name);
                (self.files.order(*id), name)
            });
        }
        self.show_saved();
        if self.film.len() == 0 {
            if let Some(song) = song.as_ref().filter(|_| clips.is_empty()) {
                let why = i18n("Add a photo or a video first, and then the song.");
                refused.push((file_name(song), why));
            }
            self.begin_video(&clips, song);
        } else if !clips.is_empty() {
            self.finish_rows();
            self.film.add(&clips, &mut self.marking.marks);
            self.arranged();
            let count = clips.len();
            let told = ni18n("{count} added", "{count} added", count as u64);
            self.announce(&told.replace("{count}", &count.to_string()));
        }
        if !refused.is_empty() {
            let told = refused.iter().take(MOST_NAMED);
            let told: Vec<_> = told.map(|(name, why)| format!("{name}\n{why}")).collect();
            tell(&self.root, &not_added(refused.len()), &told.join("\n\n"));
        }
    }
}
