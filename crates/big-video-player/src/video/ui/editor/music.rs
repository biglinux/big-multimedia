//! The song heard through all of the video: its choices beside the picture, the
//! line that tells of it under the row, and hearing it while the video plays.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use adw::prelude::*;
use big_gtk_kit::file_dialog::{self, FileRequest};
use big_media_components::media::files::AUDIO_EXTENSIONS;
use big_media_components::player_chrome::volume_readout;
use big_media_convert::{Cancel, Music, audio_tracks};
use big_media_widgets::time::playback_time;
use big_os_kit::settings::{UserDir, user_dir};
use big_relm4_components::task::spawn_blocking_result;
use gtk::glib;

use super::side::{boxed_list, heads, page};
use super::{Editor, Input};
use crate::i18n::i18n;
use crate::player::mpv_backend::{EndReason, MpvBackend, PlayerEvent, TargetSource};
use crate::settings::{Settings, keys};
use crate::video::ui::media_adjust::level_row::{LevelRow, LevelSpec, level_list};

/// How loud a song is at first, under what is said.
const USUAL_VOLUME: f64 = 0.6;
/// Seconds the song may be away from where the video is.
const APART: f64 = 0.25;
/// mpv takes this long to go where it is sent.
const SENT: Duration = Duration::from_millis(600);
/// Seconds in which the song fades away, as in the new video.
const FADE: f64 = 3.0;
/// The least that mpv adds to a volume, in dB.
const SILENT: f64 = -150.0;

pub(super) fn song_name(music: &Music) -> String {
    let name = music.path.file_name().unwrap_or(music.path.as_os_str());
    name.to_string_lossy().into_owned()
}

/// The choices of the song.
pub(super) struct MusicPane {
    pub(super) root: gtk::Box,
    title: gtk::Label,
    line: gtk::Label,
    done: gtk::Button,
    volume: (gtk::Adjustment, glib::SignalHandlerId),
    is_lower: (adw::SwitchRow, glib::SignalHandlerId),
    repeats: (adw::SwitchRow, glib::SignalHandlerId),
}

impl MusicPane {
    pub(super) fn new(input: &relm4::Sender<Input>) -> Self {
        let button = |name: &str, message: fn() -> Input| {
            let button = gtk::Button::with_label(name);
            let input = input.clone();
            button.connect_clicked(move |_| _ = input.send(message()));
            button
        };
        let (head, title, line) = heads("", "");
        let done = button(&i18n("Done"), || Input::LeaveMusic);
        done.set_valign(gtk::Align::Center);
        head.append(&done);
        let volume = LevelRow::new(LevelSpec {
            title: i18n("Music Volume"),
            subtitle: None,
            range: (0.0, 200.0, 5.0),
            normal: USUAL_VOLUME * 100.0,
            initial: USUAL_VOLUME * 100.0,
            value_text: |percent| volume_readout(percent, false),
        });
        let changed = volume.adjustment.connect_value_changed({
            let input = input.clone();
            move |percent| {
                let _ = input.send(Input::MusicVolume(percent.value().round() / 100.0));
            }
        });
        let switch = |title: String, subtitle: String, message: fn(bool) -> Input| {
            let row = adw::SwitchRow::builder()
                .title(title)
                .subtitle(subtitle)
                .build();
            let input = input.clone();
            let changed =
                row.connect_active_notify(move |row| _ = input.send(message(row.is_active())));
            (row, changed)
        };
        let is_lower = switch(
            i18n("Lower When Someone Speaks"),
            i18n("Heard only in the new video"),
            Input::LowerMusic,
        );
        let repeats = switch(
            i18n("Repeat Until the End"),
            i18n("When it is shorter than the video"),
            Input::RepeatMusic,
        );
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .build();
        content.append(&level_list([&volume]));
        content.append(&boxed_list(&[
            is_lower.0.upcast_ref(),
            repeats.0.upcast_ref(),
        ]));
        let foot = [
            button(&i18n("Change"), || Input::ChooseMusic),
            button(&i18n("Remove"), || Input::RemoveMusic),
        ];
        foot[0].set_tooltip_text(Some(&i18n("Choose another song")));
        foot[1].set_tooltip_text(Some(&i18n("Leave the video without this song")));
        let root = page(&head, &content, &foot.map(Cast::upcast));
        Self {
            root,
            title,
            line,
            done,
            volume: (volume.adjustment, changed),
            is_lower,
            repeats,
        }
    }

    pub(super) fn show(&self, music: &Music) {
        self.title.set_label(&song_name(music));
        let (volume, changed) = &self.volume;
        volume.block_signal(changed);
        volume.set_value(music.volume * 100.0);
        volume.unblock_signal(changed);
        for ((row, changed), is_active) in [
            (&self.is_lower, music.is_lower_under_voices),
            (&self.repeats, music.repeats),
        ] {
            row.block_signal(changed);
            row.set_active(is_active);
            row.unblock_signal(changed);
        }
    }

    /// Say that the song lasts `seconds`, once that is known.
    fn show_length(&self, seconds: f64) {
        let told = i18n("{length}, ends together with the video");
        self.line.set_label(&if seconds > 0.0 {
            told.replace("{length}", &playback_time(seconds))
        } else {
            String::new()
        });
    }
}

/// Tells of the song under the row of photos and videos.
pub(super) struct SongBar {
    pub(super) root: gtk::Button,
    name: gtk::Label,
    line: gtk::Label,
}

impl SongBar {
    pub(super) fn new(input: &relm4::Sender<Input>) -> Self {
        let label = |classes: &[&str]| {
            gtk::Label::builder()
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(classes.to_vec())
                .build()
        };
        let (name, line) = (label(&[]), label(&["dimmed"]));
        let face = gtk::Box::builder().spacing(8).build();
        face.append(&gtk::Image::from_icon_name("audio-x-generic-symbolic"));
        face.append(&name);
        face.append(&line);
        let root = gtk::Button::builder()
            .child(&face)
            .css_classes(["song-bar"])
            .visible(false)
            .build();
        let input = input.clone();
        root.connect_clicked(move |_| _ = input.send(Input::Music));
        Self { root, name, line }
    }

    pub(super) fn show(&self, music: Option<&Music>) {
        self.root.set_visible(music.is_some());
        let Some(music) = music else {
            return;
        };
        self.name.set_label(&song_name(music));
        self.line.set_label(&if music.is_lower_under_voices {
            i18n("through all of the video, lower when someone speaks")
        } else {
            i18n("through all of the video")
        });
    }
}

/// Plays the song beside mpv's video.
pub(super) struct Song {
    mpv: MpvBackend,
    music: Music,
    is_loaded: bool,
    is_playing: bool,
    /// When it was last sent elsewhere.
    sent: Option<Instant>,
    gain: f64,
}

impl Song {
    /// Open it, not playing yet, as loud as `beside` plays the video.
    fn open(music: Music, beside: &MpvBackend, input: &relm4::Sender<Input>) -> Option<Self> {
        let input = input.clone();
        let mpv = MpvBackend::new_preview(move |event| _ = input.send(Input::Song(event)));
        let mpv = mpv
            .inspect_err(|error| log::warn!("the music is not heard: {error}"))
            .ok()?;
        let settings = Settings::for_video();
        mpv.set_audio_output(&settings.get_string(keys::AUDIO_OUTPUT));
        mpv.set_volume_max(i64::from(settings.volume_max_percent()));
        mpv.set_volume(beside.get_volume());
        mpv.hold_at_end(true);
        let mut song = Self {
            mpv,
            music,
            is_loaded: false,
            is_playing: false,
            sent: None,
            gain: 1.0,
        };
        song.load();
        Some(song)
    }

    fn load(&mut self) {
        self.is_loaded = false;
        self.is_playing = false;
        self.mpv.pause();
        self.mpv
            .set_loop_mode(if self.music.repeats { "file" } else { "" });
        let path = big_media_engines::url::path_text(&self.music.path);
        self.mpv.load_file(&path, TargetSource::Person);
    }

    fn change(&mut self, music: &Music) {
        let before = std::mem::replace(&mut self.music, music.clone());
        if before.path != music.path {
            self.load();
        } else if before.repeats != music.repeats {
            self.mpv
                .set_loop_mode(if music.repeats { "file" } else { "" });
        }
    }

    #[cfg(test)]
    pub(super) fn place(&self) -> f64 {
        self.mpv.get_position()
    }

    /// Be where the video is: at `second` of `total`, and playing or not.
    fn follow(&mut self, second: f64, total: f64, is_playing: bool) {
        if !self.is_loaded {
            return;
        }
        if !is_playing {
            if self.is_playing {
                self.mpv.pause();
                self.is_playing = false;
            }
            return;
        }
        let fade = FADE.min(total / 4.0);
        let left = ((total - second) / fade.max(0.01)).clamp(0.0, 1.0);
        let gain = self.music.volume * left;
        if (gain - self.gain).abs() > f64::EPSILON {
            self.gain = gain;
            self.mpv.set_volume_gain((20.0 * gain.log10()).max(SILENT));
        }
        let lasts = self.mpv.get_duration();
        let place = place_in(second, lasts, self.music.repeats);
        let Some(place) = place else {
            self.mpv.pause();
            self.is_playing = false;
            return;
        };
        let apart = (self.mpv.get_position() - place).abs();
        let is_there = apart < APART || (self.music.repeats && lasts - apart < APART);
        let is_on_its_way = self.sent.is_some_and(|sent| sent.elapsed() < SENT);
        if !self.is_playing || (!is_there && !is_on_its_way) {
            if !is_there {
                self.sent = Some(Instant::now());
                self.mpv.seek_absolute(place);
            }
            self.mpv.play();
            self.is_playing = true;
        }
    }
}

/// Where a song of `lasts` seconds is after `second`; `None` once it is over.
fn place_in(second: f64, lasts: f64, repeats: bool) -> Option<f64> {
    if repeats && lasts > 0.0 {
        return Some(second % lasts);
    }
    (second < lasts).then_some(second)
}

impl Editor {
    /// Play the music of the video, or none.
    pub(super) fn show_song(&mut self) {
        let Some(music) = self.film.music() else {
            self.song = None;
            return;
        };
        if let Some(song) = &mut self.song {
            song.change(music);
        } else if let Some(mpv) = self.mpv() {
            self.side.music.show_length(0.0);
            self.song = Song::open(music.clone(), &mpv, &self.input);
        }
        self.follow_song();
    }

    pub(super) fn follow_song(&mut self) {
        if self.song.is_none() {
            return;
        }
        let (second, total) = (self.second(), self.total());
        let is_playing = self.is_playing && !self.is_ended;
        if let Some(song) = &mut self.song {
            song.follow(second, total, is_playing);
        }
    }

    pub(super) fn song_told(&mut self, event: PlayerEvent) {
        let Some(song) = &mut self.song else {
            return;
        };
        match event {
            PlayerEvent::FileLoaded(_) => {
                song.is_loaded = true;
                let lasts = song.mpv.get_duration();
                self.side.music.show_length(lasts);
                self.follow_song();
            }
            PlayerEvent::DurationChanged(seconds) => self.side.music.show_length(seconds),
            PlayerEvent::EndFile(EndReason::Error) => {
                let name = song_name(&song.music);
                self.parts.notice.show(&not_heard(&name));
            }
            _ => {}
        }
    }

    pub(super) fn change_music(&mut self, message: Input) {
        let marks = &mut self.marking.marks;
        let mut music = self.film.music().cloned();
        match (message, &mut music) {
            (Input::Music, Some(_)) => {
                self.leave_tool();
                self.title = None;
                self.list_titles();
                self.side.show_music(true);
                self.parts.split.set_show_sidebar(true);
                self.side.music.done.grab_focus();
                return;
            }
            (Input::LeaveMusic, _) => {
                self.side.show_music(false);
                return;
            }
            (Input::Music | Input::ChooseMusic, _) => {
                self.choose_music();
                return;
            }
            (Input::MusicRead(path, Err(problem)), _) => {
                let name = path.file_name().unwrap_or(path.as_os_str());
                let heading = i18n("“{file}” cannot be the music");
                let heading = heading.replace("{file}", &name.to_string_lossy());
                big_converter_ui::tell(&self.root, &heading, &problem);
                return;
            }
            (Input::MusicRead(path, Ok(())), chosen) => {
                self.film.set_music(
                    Some(match chosen.take() {
                        Some(before) => Music { path, ..before },
                        None => Music {
                            path,
                            volume: USUAL_VOLUME,
                            is_lower_under_voices: true,
                            repeats: true,
                        },
                    }),
                    marks,
                );
                self.arranged();
                self.change_music(Input::Music);
                return;
            }
            (Input::MusicVolume(volume), Some(_)) => self.film.set_music_volume(volume, marks),
            (Input::LowerMusic(is_lower), Some(music)) => {
                music.is_lower_under_voices = is_lower;
                self.film.set_music(Some(music.clone()), marks);
            }
            (Input::RepeatMusic(repeats), Some(music)) => {
                music.repeats = repeats;
                self.film.set_music(Some(music.clone()), marks);
            }
            (Input::RemoveMusic, Some(_)) => self.film.set_music(None, marks),
            _ => return,
        }
        self.arranged();
    }

    fn choose_music(&self) {
        let mut request = FileRequest::open_file()
            .titled(i18n("Choose the Music"))
            .offering_suffixes(i18n("Audio Files"), AUDIO_EXTENSIONS);
        let before = self.film.music().and_then(|music| music.path.parent());
        let folder = before.map(PathBuf::from);
        let folder = folder.or_else(|| user_dir(UserDir::Music));
        if let Some(folder) = folder {
            request = request.starting_in(folder);
        }
        let input = self.input.clone();
        file_dialog::present(Some(self.root.upcast_ref()), request, move |answer| {
            let Some(path) = file_dialog::local_path(answer) else {
                return;
            };
            let read = path.clone();
            spawn_blocking_result(
                move || can_be_heard(&read),
                move |heard| _ = input.send(Input::MusicRead(path, heard)),
            );
        });
    }
}

/// Or why it cannot.
fn can_be_heard(path: &Path) -> Result<(), String> {
    let tracks = audio_tracks(path, &Cancel::default()).map_err(|error| error.to_string())?;
    if tracks.is_empty() {
        return Err(i18n("There is no sound in this file."));
    }
    Ok(())
}

fn not_heard(name: &str) -> String {
    i18n("The music “{file}” cannot be read. Choose another, or remove it.").replace("{file}", name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_song_is_where_the_video_is() {
        assert_eq!(place_in(7.0, 3.0, true), Some(1.0));
        assert_eq!(place_in(2.0, 3.0, false), Some(2.0));
        assert_eq!(place_in(3.5, 3.0, false), None);
    }
}
