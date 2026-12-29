//! The videos that play over the picture. Each has an mpv of its own, which
//! draws in the processor: a box of the picture is small, and no two of them
//! have to share the card.

use std::path::PathBuf;
use std::sync::Arc;

use adw::prelude::*;
use big_media_data::settings::{Settings, keys};
use big_media_runtime::player::mpv_backend::{EndReason, MpvBackend, PlayerEvent};
use big_video_converter::{OnTop, OnTopKind};

use super::on_top::OnTopAct;
use crate::video::ui::editor::in_step::InStep;
use crate::video::ui::editor::picture::decibels;
use crate::video::ui::editor::{Editor, Input};
use crate::video::ui::preferences::mpv_options;
use crate::video::ui::video_shell::render::{Screen, ScreenOptions};

/// One is made ready so many seconds before it shows, and leaves as many after:
/// each takes the memory of a player.
const READY: f64 = 4.0;

/// One of them.
pub struct Playing {
    /// Tells its events from those of the others.
    id: u64,
    path: PathBuf,
    /// What is seen of it.
    pub root: adw::Bin,
    screen: Screen,
    step: InStep,
    volume: Option<f64>,
    /// It was given to its mpv, which comes up with the widget.
    is_asked: bool,
}

/// What it does at `second` of the clip under it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Doing {
    RestsAt(f64),
    PlaysAt(f64),
}

impl Playing {
    fn new(id: u64, path: PathBuf, editor: &Editor) -> Self {
        let root = adw::Bin::new();
        let screen = Screen::new();
        root.set_child(Some(&screen.overlay));
        let (events, heard) = async_channel::bounded::<PlayerEvent>(32);
        let input = editor.input.clone();
        gtk::glib::spawn_future_local(async move {
            while let Ok(event) = heard.recv().await {
                let _ = input.send(Input::OnTop(OnTopAct::Heard(id, event)));
            }
        });
        let settings = Settings::for_video();
        let volume = editor.mpv().map(|mpv| mpv.get_volume());
        let most = i64::from(settings.volume_max_percent());
        screen.wire(
            &root,
            ScreenOptions {
                custom_mpv_options: mpv_options(&settings),
                audio_output: settings.get_string(keys::AUDIO_OUTPUT),
                render_mode: "sw".to_owned(),
                notice: editor.widgets.notice.clone(),
                events,
                prepare: Box::new(move |mpv| {
                    mpv.set_volume_max(most);
                    if let Some(volume) = volume {
                        mpv.set_volume(volume);
                    }
                    mpv.set_save_position(false);
                    mpv.set_sub_visibility(false);
                    mpv.hold_at_end(true);
                    // It fills its box, as in the new video.
                    mpv.set_panscan(1.0);
                }),
                failed: Box::new(|error| log::warn!("a video on top is not shown: {error}")),
            },
        );
        Self {
            id,
            path,
            root,
            screen,
            step: InStep::default(),
            volume: None,
            is_asked: false,
        }
    }

    pub fn mpv(&self) -> Option<Arc<MpvBackend>> {
        self.screen.mpv.borrow().clone()
    }

    /// Do what `one`, which this is, does at `second` of the clip under it.
    fn follow(&mut self, one: &OnTop, second: f64, is_playing: bool) {
        let (Some(mpv), OnTopKind::Video { from, volume, .. }) = (self.mpv(), &one.kind) else {
            return;
        };
        if !self.is_asked {
            self.is_asked = true;
            self.step.load(&self.path, &mpv);
        }
        if self.volume.replace(*volume) != Some(*volume) {
            mpv.set_volume_gain(decibels(*volume));
        }
        let lasts = mpv.get_duration();
        match doing(one, *from, lasts, second, is_playing) {
            Doing::RestsAt(place) => self.step.rest_at(place, &mpv),
            Doing::PlaysAt(place) => self.step.play_at(place, None, &mpv),
        }
    }
}

/// What a video of `lasts` seconds that is over the picture as `one`, `from`
/// this second of it on, does at `second` of the clip.
fn doing(one: &OnTop, from: f64, lasts: f64, second: f64, is_playing: bool) -> Doing {
    let place = second.clamp(one.shown.start, one.shown.stop) - one.shown.start + from;
    let is_shown = (one.shown.start..one.shown.stop).contains(&second);
    // Its last picture stays once it is over.
    if lasts > 0.0 && place >= lasts {
        Doing::RestsAt(lasts)
    } else if is_shown && is_playing {
        Doing::PlaysAt(place)
    } else {
        Doing::RestsAt(place)
    }
}

impl Editor {
    /// Have a player for each video that is over the picture now or soon.
    pub fn ready_on_top(&mut self) {
        let second = self.second_of_file();
        let mut before = std::mem::take(&mut self.playing);
        let is_near = |one: &OnTop| {
            (one.shown.start - READY..one.shown.stop + READY).contains(&second) && self.is_loaded
        };
        let on_top = self.marking.marks.changes().on_top.iter().enumerate();
        let near = on_top.filter_map(|(place, one)| match &one.kind {
            OnTopKind::Video { path, .. } if is_near(one) => Some((place, path.clone())),
            _ => None,
        });
        let near: Vec<_> = near.collect();
        let mut playing = Vec::new();
        for (place, path) in near {
            let known = before.iter().position(|(_, video)| video.path == path);
            let video = known.map(|at| before.remove(at).1);
            let video = video.or_else(|| {
                let id = self.playing_ids.next()?;
                Some(Playing::new(id, path, self))
            });
            playing.extend(video.map(|video| (place, video)));
        }
        self.playing = playing;
        let roots = self.playing.iter().map(|(_, video)| video.root.clone());
        self.widgets
            .on_top
            .take_in(roots.map(Cast::upcast).collect());
    }

    /// Have them be where the clip under them is, and playing or not.
    pub fn follow_on_top(&mut self) {
        if self.playing.is_empty() {
            return;
        }
        let second = self.second_of_file();
        let is_playing = self.is_playing && !self.is_ended;
        for (place, video) in &mut self.playing {
            if let Some(one) = self.marking.marks.changes().on_top.get(*place) {
                video.follow(one, second, is_playing);
            }
        }
    }

    /// The player of the one at `place`.
    pub fn playing_at(&self, place: usize) -> Option<&Playing> {
        let found = self.playing.iter().find(|(at, _)| *at == place);
        found.map(|(_, video)| video)
    }

    pub fn heard_on_top(&mut self, id: u64, event: PlayerEvent) {
        let Some((_, video)) = self.playing.iter_mut().find(|(_, video)| video.id == id) else {
            return;
        };
        match event {
            PlayerEvent::FileLoaded => {
                video.step.loaded();
                self.follow_on_top();
            }
            PlayerEvent::EndFile(EndReason::Error) => {
                log::warn!("{} is not shown on top", video.path.display());
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use big_media_convert::Cut;

    use super::*;

    #[test]
    fn a_video_on_top_starts_and_ends_with_its_time() {
        let one = OnTop {
            kind: OnTopKind::Video {
                path: PathBuf::new(),
                from: 2.0,
                volume: 0.0,
            },
            shown: Cut {
                start: 10.0,
                stop: 20.0,
            },
            place: [0.0, 0.0, 1.0, 1.0],
        };
        for (second, is_playing, expected) in [
            (8.0, true, Doing::RestsAt(2.0)),
            (12.0, true, Doing::PlaysAt(4.0)),
            (12.0, false, Doing::RestsAt(4.0)),
            // It has 7 seconds, of which 5 are left.
            (16.0, true, Doing::RestsAt(7.0)),
        ] {
            assert_eq!(doing(&one, 2.0, 7.0, second, is_playing), expected);
        }
        // Nobody knows its length yet.
        assert_eq!(doing(&one, 2.0, 0.0, 16.0, true), Doing::PlaysAt(8.0));
    }
}
