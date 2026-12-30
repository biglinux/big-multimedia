//! Following mpv while it plays the open clip.

use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use big_media_data::settings::{Settings, keys};
use big_media_runtime::player::mpv_backend::{EndReason, MpvBackend, PlayerEvent};
use gtk::glib;

use super::layout::Widgets;
use super::{Editor, Input, SETTLED};
use crate::video::ui::marking::sound::SoundSource;
use crate::video::ui::preferences::{apply_picture_preferences, mpv_options};
use crate::video::ui::video_shell::playback::unplayable_text;
use crate::video::ui::video_shell::render::{Screen, ScreenOptions};

impl Editor {
    pub(super) fn mpv(&self) -> Option<Arc<MpvBackend>> {
        self.screen.mpv.borrow().clone()
    }

    /// Pause the clip that is open.
    pub(super) fn hold_clip(&self) {
        if let Some(mpv) = self.mpv() {
            mpv.pause();
        }
    }

    /// Reflect what happens in mpv.
    pub(super) fn follow(&mut self, event: PlayerEvent) {
        let Some(mpv) = self.mpv() else {
            return;
        };
        match event {
            PlayerEvent::FileLoaded => self.loaded(&mpv),
            PlayerEvent::VideoChanged if self.is_loaded => self.video_changed(&mpv),
            PlayerEvent::DurationChanged(seconds) if self.is_loaded && self.photo.is_none() => {
                self.marking.marks.set_duration(seconds);
                if self.marking.is_open() {
                    self.marking.show(mpv.get_position());
                }
            }
            // Until the file is there, they are told of the one before it.
            PlayerEvent::PositionChanged(position) if self.is_loaded => {
                self.follow_position(position, &mpv);
            }
            PlayerEvent::Seeked(position) if self.is_loaded => {
                if self.picture.misses_crop(&mpv) {
                    mpv.seek_absolute(position);
                }
                self.marking.seek_landed();
                self.follow_position(position, &mpv);
                if self.beside.is_some() {
                    self.wait_for_picture();
                }
            }
            PlayerEvent::PauseChanged(is_paused) => {
                self.is_playing = !is_paused;
                self.show_paused();
                self.tick();
            }
            PlayerEvent::EndFile(reason) => self.ended(reason, &mpv),
            _ => {}
        }
    }

    fn follow_position(&mut self, position: f64, mpv: &MpvBackend) {
        if self.shows_cards() {
            self.follow_film(position, mpv);
        } else {
            if self.is_ended && !mpv.eof_reached() {
                self.is_ended = false;
                self.show_paused();
            }
            self.marking.follow(position, self.is_playing, Some(mpv));
            self.follow_song();
        }
        self.follow_beside();
        self.show_laid();
    }

    pub(super) fn show_paused(&mut self) {
        self.follow_song();
        self.follow_on_top();
        let is_paused = !self.is_playing || self.is_ended;
        self.marking.tray.set_paused(is_paused);
        self.bottom.transport.set_paused(is_paused);
    }

    pub(super) fn loaded(&mut self, mpv: &MpvBackend) {
        // One given to mpv twice in a row is told twice.
        if self.is_loaded {
            self.begin(mpv);
            return;
        }
        if self.film.len() == 0 {
            return;
        }
        let path = big_media_engines::url::path_text(&self.film.open().path);
        let tracks = mpv.get_track_list();
        // Told of the clip before, while mpv opens this one: its length, by which
        // its parts are taken, is not known yet.
        if mpv.get_current_file().as_deref() != Some(&*path) || tracks.is_empty() {
            return;
        }
        self.widgets.notice.withdraw(&unplayable_text());
        let duration = mpv.get_duration();
        let is_known = duration.is_finite() && !self.film.is_photo(self.film.place());
        let duration = if is_known { duration } else { 0.0 };
        self.marking.marks = self.film.take_marks(duration);
        self.is_loaded = true;
        self.heard_track = None;
        if !self.choose_track(mpv) {
            self.turn_to_track(mpv);
        }
        self.show_song();
        self.show_film();
        self.begin(mpv);
        self.video_changed(mpv);
        if let Some(laid) = self.choosing.take() {
            self.choose_laid(laid);
        }
        self.show_steps();
    }

    /// Play the first sound of the open clip that stays. Returns whether it is
    /// not the one before.
    pub(super) fn choose_track(&mut self, mpv: &MpvBackend) -> bool {
        let Some(source) = self.film.open().source.as_ref() else {
            return false;
        };
        let left_out = &self.marking.marks.changes().left_out;
        let track = source.first_sound(left_out);
        let stream = track.map_or(-1, |track| i64::from(track.stream));
        if self.heard_track == Some(stream) {
            return false;
        }
        self.heard_track = Some(stream);
        match u32::try_from(stream) {
            Ok(stream) => _ = mpv.select_audio_stream(stream),
            Err(_) => mpv.set_audio_track(-1),
        }
        self.turn_to_track(mpv);
        true
    }

    /// Look for pauses in the sound that plays, and look closer at it.
    fn turn_to_track(&mut self, mpv: &MpvBackend) {
        let path = &self.film.open().path;
        if self.marking.marks.duration() > 0.0 {
            let sound = SoundSource::playing(path, &mpv.get_track_list());
            self.pauses.turn_to(sound);
        }
        if self.marking.is_open() {
            self.marking.hear(path, Some(mpv));
        }
    }

    fn ended(&mut self, reason: EndReason, mpv: &MpvBackend) {
        if self.is_loaded && mpv.eof_reached() {
            if self.shows_cards() {
                self.clip_over();
            } else {
                self.is_ended = true;
                self.marking.end_playback(mpv.get_position(), Some(mpv));
                self.show_paused();
            }
        }
        match reason {
            EndReason::Error => self.widgets.notice.show(&unplayable_text()),
            EndReason::AudioOutputFailed => {
                let notice = EndReason::audio_output_failed_notice();
                self.widgets.notice.show(&notice);
            }
            _ => {}
        }
    }

    /// The first picture tells its size; from then on it is the rows of a tool
    /// that change something.
    fn video_changed(&mut self, mpv: &MpvBackend) {
        mpv.show_as_converted();
        if self.picture.measure(mpv) {
            self.show_edits();
        } else if !self.is_plain {
            let input = self.input.clone();
            self.settling
                .arm(SETTLED, move || _ = input.send(Input::Settled));
        }
    }
}

/// Have mpv come up on `screen` once `root` is realized, and go with it.
pub(super) fn bring_up(
    root: &adw::ApplicationWindow,
    screen: &Screen,
    widgets: &Widgets,
    settings: &Settings,
    input: &relm4::Sender<Input>,
) {
    let (events, heard) = async_channel::bounded::<PlayerEvent>(32);
    let told = input.clone();
    glib::spawn_future_local(async move {
        while let Ok(event) = heard.recv().await {
            if told.send(Input::Player(event)).is_err() {
                break;
            }
        }
    });
    let failed = input.clone();
    let preferences = settings.clone();
    screen.wire(
        root,
        ScreenOptions {
            custom_mpv_options: mpv_options(settings),
            audio_output: settings.get_string(keys::AUDIO_OUTPUT),
            render_mode: settings.get_string(keys::RENDER_MODE),
            notice: widgets.notice.clone(),
            events,
            prepare: Box::new(move |mpv| {
                mpv.set_volume_max(i64::from(preferences.volume_max_percent()));
                mpv.set_volume(preferences.video_volume_percent());
                apply_picture_preferences(mpv, &preferences);
                mpv.set_save_position(false);
                mpv.set_sub_visibility(false);
                mpv.hold_at_end(true);
                mpv.hold_images();
                mpv.follow_changes();
            }),
            failed: Box::new(move |message| _ = failed.send(Input::EngineFailed(message))),
        },
    );
    let playing = Rc::clone(&screen.mpv);
    root.connect_unrealize(move |_| {
        if let Some(mpv) = playing.borrow().as_ref() {
            mpv.shutdown_audio();
        }
    });
}
