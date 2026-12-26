//! The shell driven through its messages against a real mpv with no sound
//! output, local silence and a radio on the loopback.

use super::*;
use std::io::{Read, Write};
use std::time::{Duration, Instant};

/// 26 ms of silence: an MPEG-1 Layer III frame, 128 kbit/s at 44.1 kHz, with
/// empty side information.
fn mp3_frame() -> Vec<u8> {
    let mut frame = vec![0xFF, 0xFB, 0x90, 0x00];
    frame.resize(417, 0);
    frame
}

/// 23 ms of silence: an ADTS frame of AAC-LC, stereo at 44.1 kHz.
fn aac_frame() -> Vec<u8> {
    vec![
        0xFF, 0xF1, 0x50, 0x80, 0x01, 0xBF, 0xFC, 0x21, 0x10, 0x04, 0x60, 0x8C, 0x1C,
    ]
}

/// Serve `frame` without end at `/<any name>`, twenty times faster than it
/// plays, and return the address.
fn radio(frame: Vec<u8>) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut client in listener.incoming().flatten() {
            let second = frame.repeat(38);
            std::thread::spawn(move || {
                let _ = client.read(&mut [0; 4096]);
                let mut sent = client.write_all(b"HTTP/1.0 200 OK\r\n\r\n");
                while sent.is_ok() {
                    std::thread::sleep(Duration::from_millis(50));
                    sent = client.write_all(&second);
                }
            });
        }
    });
    address
}

/// `seconds` of 8 kHz mono silence at `dir/name`.
fn song(dir: &Path, name: &str, seconds: u32) -> String {
    let data_len = 16_000 * seconds;
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + data_len).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    for field in [16_u32, 0x0001_0001, 8000, 16_000, 0x0010_0002] {
        wav.extend(field.to_le_bytes());
    }
    wav.extend(b"data");
    wav.extend(data_len.to_le_bytes());
    wav.resize(wav.len() + data_len as usize, 0);
    let path = dir.join(name);
    std::fs::write(&path, wav).unwrap();
    path.to_str().unwrap().to_owned()
}

/// Run the main loop for `time`.
fn settle(time: Duration) {
    let end = Instant::now() + time;
    while Instant::now() < end {
        while glib::MainContext::default().iteration(false) {}
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// A feed whose one episode is at `url`, opened from the podcast tab.
fn podcast(url: &str) -> AudioShellInput {
    AudioShellInput::PodcastFeedResolved {
        request: 0,
        feed: Ok(PodcastFeed {
            title: "Feed".into(),
            description: String::new(),
            image_url: None,
            episodes: vec![crate::library::podcast::PodcastEpisode {
                title: "Episode".into(),
                description: String::new(),
                audio_url: url.to_owned(),
                duration: None,
                pub_date: None,
            }],
            skipped: 0,
        }),
    }
}

struct Journey {
    player: crate::AudioEmbed,
    _relm: relm4::RelmApp<()>,
}

impl Journey {
    /// The open player with its saved queue read. The caller runs in an
    /// isolated home: this writes its settings.
    fn open() -> Self {
        super::assert_isolated_home();
        // A host keeps numbers in C for libmpv; the session's LC_NUMERIC may not be.
        gtk::disable_setlocale();
        gtk::init().unwrap();
        adw::init().unwrap();
        Settings::for_audio().put_string(keys::AUDIO_OUTPUT, "null");
        let app = adw::Application::builder()
            .application_id("br.com.biglinux.AudioJourneyTest")
            .build();
        app.register(gio::Cancellable::NONE).unwrap();
        let journey = Self {
            _relm: relm4::RelmApp::<()>::from_app(app),
            player: crate::open_in_application(),
        };
        journey.wait("queue restored", |shell| shell.queue_ready);
        journey
    }

    fn send(&self, message: AudioShellInput) {
        self.player.controller.emit(message);
        settle(Duration::from_millis(20));
    }

    fn wait(&self, what: &str, done: impl Fn(&AudioShell) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(&self.player.controller.model()) {
            assert!(Instant::now() < deadline, "timed out: {what}");
            settle(Duration::from_millis(20));
        }
    }

    fn shell<T>(&self, read: impl FnOnce(&AudioShell) -> T) -> T {
        read(&self.player.controller.model())
    }

    /// Wait until mpv has `path` loaded and the shell took note of it.
    fn wait_loaded(&self, path: &str) {
        self.wait(path, |shell| {
            shell.current_file == path
                && shell.mpris_state.track_id.lock().unwrap().is_some()
                && shell.mpv.as_ref().unwrap().get_current_file().as_deref() == Some(path)
        });
    }

    /// Fill the queue with `songs`, the first playing.
    fn play(&self, songs: &[String]) {
        self.send(AudioShellInput::PlaylistTracksForQueue(
            songs.iter().map(Track::new_external_path).collect(),
        ));
        self.wait_loaded(&songs[0]);
    }

    fn tune_in(&self, url: &str) {
        self.send(AudioShellInput::Radio(RadioPanelOutput::PlayStation {
            url: url.to_owned(),
            name: "Station".into(),
            favicon: String::new(),
        }));
        self.wait_loaded(url);
    }

    /// How often the song in the player goes back within `time`, without
    /// another one ever loading.
    fn count_loops(&self, time: Duration) -> usize {
        let song = self.shell(|shell| shell.current_file.clone());
        let end = Instant::now() + time;
        let (mut loops, mut last) = (0, 0.0);
        while Instant::now() < end {
            settle(Duration::from_millis(20));
            let position = self.shell(|shell| {
                assert_eq!(shell.current_file, song);
                shell.mpv.as_ref().unwrap().get_position()
            });
            loops += usize::from(position < last - 0.5);
            last = position;
        }
        loops
    }

    /// Press Record and return the path of the file.
    fn start_recording(&self) -> PathBuf {
        self.wait("station decoding", |shell| {
            !shell
                .mpv
                .as_ref()
                .unwrap()
                .get_audio_codec_name()
                .is_empty()
        });
        self.send(AudioShellInput::Radio(RadioPanelOutput::RecordStream));
        self.wait("recording", |shell| shell.recording_path.borrow().is_some());
        self.shell(|shell| shell.recording_path.borrow().clone())
            .unwrap()
    }

    /// Record until mpv has written part of the file, and return its path.
    fn record(&self) -> PathBuf {
        let path = self.start_recording();
        self.wait("recording under way", |_| {
            std::fs::metadata(&path).is_ok_and(|metadata| metadata.len() > 0)
        });
        path
    }
}

/// Every way to leave a station: its name and the messages it sends. `other`
/// is another station, `song` a file.
fn ways_to_leave_a_station(other: &str, song: &str) -> Vec<(&'static str, Vec<AudioShellInput>)> {
    let tray =
        |entry: &str| AudioShellInput::Tray(big_media_app::tray::TrayCommand::Menu(entry.into()));
    let play_other = || {
        AudioShellInput::Radio(RadioPanelOutput::PlayStation {
            url: other.to_owned(),
            name: "Other".into(),
            favicon: String::new(),
        })
    };
    let stop = || AudioShellInput::MprisCommand(MprisCommand::Stop);
    let play = || AudioShellInput::MprisCommand(MprisCommand::Play);
    vec![
        ("another station", vec![play_other()]),
        ("stop, then play", vec![stop(), play()]),
        (
            "a song of the queue",
            vec![AudioShellInput::Playlist(PlaylistPanelOutput::JumpTo {
                index: 1,
            })],
        ),
        (
            "Next on the bar",
            vec![AudioShellInput::Playback(AudioPlaybackBarOutput::Next)],
        ),
        ("Next in the tray", vec![tray("next")]),
        (
            "Next from a media key",
            vec![AudioShellInput::MprisCommand(MprisCommand::Next)],
        ),
        (
            "Previous on the bar",
            vec![AudioShellInput::Playback(AudioPlaybackBarOutput::Previous)],
        ),
        (
            "an opened file",
            vec![AudioShellInput::OpenPaths(vec![song.to_owned()])],
        ),
        ("a podcast", vec![podcast(other)]),
    ]
}

/// Guards: regression: whatever played after a recording was written over it.
#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn recording_survives_what_plays_next() {
    let songs_dir = tempfile::tempdir().unwrap();
    let songs = ["a.wav", "b.wav"].map(|name| song(songs_dir.path(), name, 30));
    let radio = radio(mp3_frame());
    let (station, other) = (format!("{radio}/one"), format!("{radio}/two"));
    let journey = Journey::open();
    journey.play(&songs);

    let notice_shown = || journey.shell(|shell| shell.notice.widget().is_revealed());
    for (way, messages) in ways_to_leave_a_station(&other, &songs[0]) {
        journey.tune_in(&station);
        let recording = journey.record();
        assert!(notice_shown());
        for message in messages {
            journey.send(message);
        }
        journey.wait(&format!("recording closed by {way}"), |_| {
            !sources::is_open_here(&recording)
        });
        assert!(!notice_shown(), "{way}: still says it records");
        // mpv writes whole 256 KiB blocks while recording, the rest at the end.
        let saved = std::fs::metadata(&recording).unwrap().len();
        assert!(
            saved > 256 * 1024 && !saved.is_multiple_of(256 * 1024),
            "{way}: {saved} bytes saved"
        );
        settle(Duration::from_millis(1100));
        assert_eq!(
            std::fs::metadata(&recording).unwrap().len(),
            saved,
            "{way}: written to after it ended"
        );
    }
}

/// Guards: regression: the last 256 KiB were lost with the window.
#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn recording_is_saved_whole_as_the_window_closes() {
    let station = format!("{}/one", radio(mp3_frame()));
    let journey = Journey::open();
    journey.tune_in(&station);
    let recording = journey.record();
    journey.player.window.destroy();
    journey.wait("recording closed", |_| !sources::is_open_here(&recording));
    let saved = std::fs::metadata(&recording).unwrap().len();
    assert!(!saved.is_multiple_of(256 * 1024), "{saved} bytes saved");
}

/// Guards: regression: an AAC station recorded to a file named `.mp3`, which
/// mpv refuses to write.
#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn aac_station_records_as_aac() {
    let station = format!("{}/aac", radio(aac_frame()));
    let journey = Journey::open();
    journey.tune_in(&station);
    let recording = journey.start_recording();
    journey.wait("mpv opened the file", |_| sources::is_open_here(&recording));
    settle(Duration::from_secs(1));
    journey.send(AudioShellInput::Radio(RadioPanelOutput::StopRecording));
    journey.wait("recording closed", |_| !sources::is_open_here(&recording));

    assert_eq!(recording.extension().unwrap(), "aac");
    let saved = std::fs::read(&recording).unwrap();
    assert!(saved.starts_with(&aac_frame()), "{:?}", saved.get(..13));
}

/// Serve silence that names `song` as ICY stations do, between blocks of audio.
fn naming_radio(song: &str) -> String {
    const AUDIO_BYTES: usize = 8192;
    let mut name = format!("StreamTitle='{song}';").into_bytes();
    name.resize(name.len().next_multiple_of(16), 0);
    let mut block = mp3_frame().repeat(AUDIO_BYTES / 417 + 1);
    block.truncate(AUDIO_BYTES);
    block.push(u8::try_from(name.len() / 16).unwrap());
    block.extend(name);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/named", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut client in listener.incoming().flatten() {
            let block = block.clone();
            std::thread::spawn(move || {
                let _ = client.read(&mut [0; 4096]);
                let head = format!(
                    "HTTP/1.0 200 OK\r\nContent-Type: audio/mpeg\r\nicy-metaint: {AUDIO_BYTES}\r\n\r\n"
                );
                let mut sent = client.write_all(head.as_bytes());
                while sent.is_ok() {
                    std::thread::sleep(Duration::from_millis(25));
                    sent = client.write_all(&block);
                }
            });
        }
    });
    address
}

#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn station_shows_the_song_it_names() {
    let named = naming_radio("Cássia Eller - Malandragem");
    let silent = format!("{}/silent", radio(mp3_frame()));
    let journey = Journey::open();
    let card = || {
        journey.shell(|shell| {
            [&shell.np_title, &shell.np_artist].map(|label| label.label().to_string())
        })
    };
    let song = ["Cássia Eller - Malandragem", "Station"].map(str::to_owned);
    // The second time it names the same song again.
    for _ in 0..2 {
        journey.tune_in(&named);
        journey.wait("song named", |shell| !shell.radio_song.is_empty());
        assert_eq!(card(), song);
    }
    journey.tune_in(&silent);
    settle(Duration::from_millis(500));
    assert_eq!(card(), ["Station".to_owned(), i18n("Radio")]);
}

#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn what_failed_is_not_said_of_what_plays_next() {
    let episode = format!("{}/episode", radio(mp3_frame()));
    let journey = Journey::open();
    let notice_shown = || journey.shell(|shell| shell.notice.widget().is_revealed());
    journey.send(AudioShellInput::PodcastFeedResolved {
        request: 0,
        feed: Err(crate::library::podcast::FeedError::Unreachable),
    });
    assert!(notice_shown());
    journey.send(podcast(&episode));
    assert!(!notice_shown());

    journey.send(AudioShellInput::Radio(RadioPanelOutput::PlayStation {
        url: "http://127.0.0.1:1/dead".into(),
        name: "Station".into(),
        favicon: String::new(),
    }));
    journey.wait("the first try to fail", |shell| {
        shell.notice.widget().is_revealed()
    });
    journey.send(AudioShellInput::MprisCommand(MprisCommand::Stop));
    assert!(!notice_shown());
}

#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn failed_recording_says_so() {
    use std::os::unix::fs::PermissionsExt;
    let station = format!("{}/mp3", radio(mp3_frame()));
    let journey = Journey::open();
    journey.tune_in(&station);
    let folder = sources::music_dir().unwrap().join("Radio Recordings");
    std::fs::create_dir_all(&folder).unwrap();
    let recordings = || std::fs::read_dir(&folder).unwrap().count();
    let kept = recordings();
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o500)).unwrap();
    journey.start_recording();

    journey.wait("recording given up", |shell| {
        shell.recording_path.borrow().is_none()
    });
    journey.wait("notice", |shell| {
        shell.notice.widget().title() == i18n("Recording was not saved")
    });
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(recordings(), kept);
}

/// Guards: regression: the end of the song, or moving to another, dropped the
/// marked cuts.
#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn cuts_stay_with_their_song() {
    let dir = tempfile::tempdir().unwrap();
    let songs = ["a.wav", "b.wav"].map(|name| song(dir.path(), name, 3));
    let journey = Journey::open();
    journey.play(&songs);
    journey.send(AudioShellInput::ShowTrimExport);
    // The last cut reaches the end of the song.
    let cuts = [(0.5, 1.0), (2.0, 3.0)];
    for mark in cuts.iter().flat_map(|&(start, end)| [start, end]) {
        journey.shell(|shell| {
            shell.trim.emit(TrimBarInput::SetPlayhead(mark));
            shell.trim.emit(TrimBarInput::MarkHere);
        });
    }
    journey.wait("cuts marked", |shell| shell.trim_ranges == cuts);

    journey.wait("the end held", |shell| {
        shell.mpv.as_ref().unwrap().eof_reached() && !shell.is_playing
    });
    let trims_first = |shell: &AudioShell| shell.current_file == songs[0] && shell.trim_active;
    assert!(journey.shell(trims_first));
    journey.send(AudioShellInput::MprisCommand(MprisCommand::PlayPause));
    journey.wait("played again from the start", |shell| {
        let mpv = shell.mpv.as_ref().unwrap();
        shell.is_playing && (0.1..1.0).contains(&mpv.get_position())
    });

    journey.send(AudioShellInput::Trim(TrimBarOutput::PlaySelection(true)));
    let loops = journey.count_loops(Duration::from_secs(5));
    assert!(journey.shell(trims_first));
    assert!(loops >= 2, "{loops} loops of 1.5 s of cuts in 5 s");
    journey.send(AudioShellInput::Trim(TrimBarOutput::PlaySelection(false)));

    let next_ways = [
        AudioShellInput::Playback(AudioPlaybackBarOutput::Next),
        AudioShellInput::MprisCommand(MprisCommand::Next),
        AudioShellInput::Playlist(PlaylistPanelOutput::JumpTo { index: 1 }),
    ];
    for next in next_ways {
        let way = format!("{next:?}");
        journey.send(next);
        journey.wait_loaded(&songs[1]);
        journey.wait("the other song has none", |shell| {
            shell.trim_ranges.is_empty()
        });
        journey.send(AudioShellInput::Playback(AudioPlaybackBarOutput::Previous));
        journey.wait_loaded(&songs[0]);
        journey.wait(&format!("cuts back after {way}"), |shell| {
            shell.trim_active && shell.trim_ranges == cuts
        });
    }
}

#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn adding_songs_keeps_the_paused_one() {
    let dir = tempfile::tempdir().unwrap();
    let songs = ["a.wav", "b.wav", "c.wav"].map(|name| song(dir.path(), name, 30));
    let journey = Journey::open();
    journey.play(&songs[..1]);
    journey.send(AudioShellInput::MprisCommand(MprisCommand::Pause));
    journey.wait("paused", |shell| !shell.is_playing);

    let track = |index: usize| Track::new_external_path(&songs[index]);
    let additions = [
        AudioShellInput::NodeTracksResolved {
            tracks: vec![track(1)],
            play_now: false,
        },
        AudioShellInput::DroppedResolved {
            insert_pos: 0,
            tracks: vec![track(2)],
        },
    ];
    for (added, addition) in additions.into_iter().enumerate() {
        journey.send(addition);
        settle(Duration::from_millis(300));
        journey.shell(|shell| {
            assert_eq!(shell.queue.len(), 2 + added);
            assert_eq!(shell.current_file, songs[0]);
            assert!(!shell.is_playing);
        });
    }
}

/// Guards: regression: the entry that took a removed song's place was taken
/// for the playing one, so the title was wrong and Next skipped it.
#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn removed_song_plays_on() {
    let dir = tempfile::tempdir().unwrap();
    let songs = ["a.wav", "b.wav", "c.wav"].map(|name| song(dir.path(), name, 30));
    let journey = Journey::open();
    let title = || journey.shell(|shell| shell.mpris_state.snapshot.lock().unwrap().title.clone());
    let remove = |indices: &[usize]| {
        journey.send(AudioShellInput::Playlist(
            PlaylistPanelOutput::RemoveTracks {
                indices: indices.to_vec(),
            },
        ));
    };
    let next = || AudioShellInput::MprisCommand(MprisCommand::Next);

    journey.play(&songs);
    let playing = title();
    remove(&[0]);
    settle(Duration::from_millis(200));
    assert_eq!(title(), playing);
    assert!(journey.shell(|shell| shell.current_file == songs[0] && shell.is_playing));
    journey.send(next());
    journey.wait_loaded(&songs[1]);

    // The last one: nothing follows it, and Previous goes to the one before.
    journey.send(next());
    journey.wait_loaded(&songs[2]);
    let playing = title();
    remove(&[1]);
    assert_eq!(title(), playing);
    assert!(journey.shell(|shell| !shell.mpris_state.snapshot.lock().unwrap().can_next));
    journey.send(AudioShellInput::Playback(AudioPlaybackBarOutput::Previous));
    journey.wait_loaded(&songs[1]);

    let playing = title();
    journey.send(AudioShellInput::Playlist(PlaylistPanelOutput::ClearQueue {
        confirmed: true,
        with_undo: true,
    }));
    assert_eq!(title(), playing);
    journey.send(AudioShellInput::Undo);
    journey.wait("the queue is back around the song", |shell| {
        shell.beside_queue.is_none()
            && shell.is_playing
            && shell.queue.current().unwrap().file_path == songs[1]
    });
}

/// Guards: regression: the queue drew the old stars again at its next change.
#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn rating_stays_after_queue_changes() {
    let dir = tempfile::tempdir().unwrap();
    let path = song(dir.path(), "a.wav", 30);
    let journey = Journey::open();
    journey.play(std::slice::from_ref(&path));
    let rated = Track {
        id: 7,
        ..Track::new_external_path(&path)
    };
    let enqueue = || AudioShellInput::NodeTracksResolved {
        tracks: vec![rated.clone()],
        play_now: false,
    };
    let ratings = || {
        journey.shell(|shell| {
            let tracks = shell.queue.tracks().iter();
            tracks.map(|track| track.rating).collect::<Vec<_>>()
        })
    };
    journey.send(enqueue());
    journey.send(enqueue());
    journey.send(AudioShellInput::Playlist(PlaylistPanelOutput::RateTrack {
        id: 7,
        rating: 4,
    }));
    assert_eq!(ratings(), [0, 4, 4], "every entry of the rated song");
    journey.send(AudioShellInput::Undo);
    assert_eq!(ratings(), [0, 4]);
}

/// Guards: regression: Undo brought back the tags from before an edit.
#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn written_tags_reach_every_entry() {
    let dir = tempfile::tempdir().unwrap();
    let [path, episode] = ["a.wav", "episode.wav"].map(|name| song(dir.path(), name, 30));
    let journey = Journey::open();
    journey.play(std::slice::from_ref(&path));
    journey.send(AudioShellInput::NodeTracksResolved {
        tracks: vec![Track::new_external_path(&path)],
        play_now: false,
    });
    let write = |title: &str| {
        journey.send(AudioShellInput::TagsWritten(Box::new(Track {
            title: Some(title.into()),
            ..Track::new_external_path(&path)
        })));
    };
    let titles = |tracks: &[Track]| -> Vec<_> {
        tracks
            .iter()
            .filter_map(|track| track.title.clone())
            .collect()
    };
    write("Novo");
    assert_eq!(
        journey.shell(|shell| titles(shell.queue.tracks())),
        ["Novo", "Novo"]
    );
    journey.send(AudioShellInput::Undo);
    assert_eq!(
        journey.shell(|shell| titles(shell.queue.tracks())),
        ["Novo"]
    );

    journey.send(podcast(&episode));
    journey.wait_loaded(&episode);
    write("Outro");
    let set_aside = journey.shell(|shell| titles(&shell.saved_music_queue.as_ref().unwrap().0));
    assert_eq!(set_aside, ["Outro"]);
}

/// Guards: regression: Undo among episodes replaced them with songs.
#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn undo_keeps_songs_and_episodes_apart() {
    let dir = tempfile::tempdir().unwrap();
    let paths =
        ["a.wav", "b.wav", "episode.wav", "opened.wav"].map(|name| song(dir.path(), name, 30));
    let [first, second, episode, opened] = &paths;
    let journey = Journey::open();
    let queued = || journey.shell(queued);
    journey.play(std::slice::from_ref(first));
    journey.send(AudioShellInput::NodeTracksResolved {
        tracks: vec![Track::new_external_path(second)],
        play_now: false,
    });

    journey.send(podcast(episode));
    journey.wait_loaded(episode);
    journey.send(AudioShellInput::Undo);
    assert_eq!(queued(), [episode.as_str()]);

    journey.send(AudioShellInput::MprisCommand(MprisCommand::OpenUri(
        opened.clone(),
    )));
    journey.wait_loaded(opened);
    assert_eq!(queued(), [first, second, opened].map(String::as_str));
    let episodes_kept = journey.shell(|shell| {
        let podcasts = shell.saved_podcast_queue.as_ref();
        podcasts.is_some_and(|(tracks, _)| tracks.len() == 1)
    });
    assert!(episodes_kept);
    journey.send(AudioShellInput::Undo);
    assert_eq!(queued(), [first.as_str(), second.as_str()]);
    journey.send(AudioShellInput::Undo);
    assert_eq!(queued(), [first.as_str()]);
}

/// Guards: regression: Next started the same song again while it repeats.
#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn next_leaves_a_repeating_song() {
    let dir = tempfile::tempdir().unwrap();
    let songs = ["a.wav", "b.wav", "c.wav", "d.wav"].map(|name| song(dir.path(), name, 30));
    let journey = Journey::open();
    journey.play(&songs);
    journey.send(AudioShellInput::MprisCommand(MprisCommand::SetLoopStatus(
        big_media_app::mpris::LoopStatus::Track,
    )));
    let end_song = || {
        journey.shell(|shell| shell.mpv.as_ref().unwrap().seek_absolute(29.8));
        settle(Duration::from_secs(1));
    };

    journey.send(AudioShellInput::Playback(AudioPlaybackBarOutput::Next));
    journey.wait_loaded(&songs[1]);
    journey.send(AudioShellInput::Tray(
        big_media_app::tray::TrayCommand::Menu("next".into()),
    ));
    journey.wait_loaded(&songs[2]);
    journey.send(AudioShellInput::MprisCommand(MprisCommand::Next));
    journey.wait_loaded(&songs[3]);
    end_song();
    assert!(journey.shell(|shell| shell.is_playing && shell.current_file == songs[3]));

    // Taken out of the queue, it has no turn left to repeat, and the song
    // before it already had its own.
    journey.send(AudioShellInput::Playlist(
        PlaylistPanelOutput::RemoveTracks { indices: vec![3] },
    ));
    end_song();
    assert!(!journey.shell(|shell| shell.is_playing));
    assert!(journey.shell(|shell| shell.queue.repeat() == RepeatMode::One));
}

/// Guards: regression: the desktop's media controls kept the cover of the last
/// song, and showed a length, while a station played.
#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn station_has_no_cover_or_length() {
    let dir = tempfile::tempdir().unwrap();
    let journey = Journey::open();
    journey.play(&[song(dir.path(), "a.wav", 30)]);
    settle(Duration::from_millis(500));
    journey.shell(|shell| {
        *shell.mpris_state.art_url.lock().unwrap() = "file:///cover.jpg".into();
    });
    let published = || journey.shell(|shell| shell.mpris_state.snapshot.lock().unwrap().clone());
    assert!(published().duration_secs > 29.0);

    journey.tune_in(&format!("{}/mp3", radio(mp3_frame())));
    settle(Duration::from_secs(1));
    assert_eq!(published().art_url, "");
    assert_eq!(published().duration_secs, 0.0);
}

/// Guards: regression: a library song opened from the Files tab was queued
/// without its id, so its rating and play count were not its own.
#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn file_opened_by_path_keeps_its_library_record() {
    let dir = tempfile::tempdir().unwrap();
    let path = song(dir.path(), "a.wav", 30);
    let journey = Journey::open();
    let id = journey.shell(|shell| {
        let conn = shell.db.as_ref().unwrap().lock().unwrap();
        let id = queries::insert_track(&conn, &Track::new_external_path(&path)).unwrap();
        queries::update_track_rating(&conn, id, 4).unwrap();
        id
    });
    journey.send(AudioShellInput::Files(FileBrowserOutput::PlayFile {
        path: path.clone(),
        title: "a.wav".into(),
    }));
    journey.wait_loaded(&path);
    let queued = journey.shell(|shell| {
        let tracks = shell.queue.tracks().iter();
        let queued: Vec<_> = tracks.map(|track| (track.id, track.rating)).collect();
        let conn = shell.db.as_ref().unwrap().lock().unwrap();
        queries::delete_track(&conn, id).unwrap();
        queued
    });
    assert_eq!(queued.last(), Some(&(id, 4)));
}

/// The dialog on top of the player window.
fn open_dialog(journey: &Journey) -> Option<adw::Dialog> {
    let window = journey
        .player
        .window
        .downcast_ref::<adw::ApplicationWindow>();
    window.unwrap().visible_dialog()
}

fn wait_dialog(journey: &Journey, what: &str, open: bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while open_dialog(journey).is_some() != open {
        assert!(Instant::now() < deadline, "timed out: {what}");
        settle(Duration::from_millis(20));
    }
    // A closed dialog leaves its window once its animation ends.
    settle(Duration::from_millis(600));
}

/// Guards: regression: once closed, the scan window never opened again, so a
/// running scan could not be cancelled.
#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn closed_scan_window_opens_again() {
    let journey = Journey::open();
    let db = journey.shell(|shell| shell.db.clone().unwrap());
    let scan_now = || {
        journey.send(AudioShellInput::Library(LibraryPanelOutput::ScanNow));
    };
    let running = {
        // The scan waits for the library, and so lasts.
        let conn = db.lock().unwrap();
        queries::add_watch_folder(&conn, "/nonexistent/music").unwrap();
        scan_now();
        wait_dialog(&journey, "scan window", true);
        open_dialog(&journey).unwrap().close();
        wait_dialog(&journey, "scan window closed", false);
        scan_now();
        wait_dialog(&journey, "scan window by Scan Now", true);
        open_dialog(&journey).unwrap().close();
        wait_dialog(&journey, "scan window closed again", false);
        journey.shell(|shell| shell.scan_slot.0.borrow().clone().unwrap())
    };
    let notice = journey.shell(|shell| shell.notice.widget().clone());
    journey.wait("scan ended", |shell| {
        shell.scan_slot.0.borrow().is_none() && notice.is_revealed()
    });
    notice.emit_by_name::<()>("button-clicked", &[]);
    wait_dialog(&journey, "scan window by Show", true);
    assert_eq!(open_dialog(&journey).unwrap().title(), i18n("Library Scan"));

    let conn = db.lock().unwrap();
    conn.execute("DELETE FROM watch_folders", []).unwrap();
    assert_eq!(running.problems().count, 1);
}

/// Guards: recovery: after the library failed to open, the first file played
/// replaced the saved queue once Retry opened it.
#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn retried_library_keeps_the_saved_queue() {
    use crate::db::queries_advanced::load_queue_session;
    let dir = tempfile::tempdir().unwrap();
    let [kept, opened] = ["kept.wav", "opened.wav"].map(|name| song(dir.path(), name, 30));
    let library = crate::db::db_path().unwrap();
    {
        let conn = crate::db::open_database().unwrap();
        let conn = conn.lock().unwrap();
        let mut session = load_queue_session(&conn).unwrap();
        session.music.tracks = vec![Track::new_external_path(&kept)];
        session.music.current = Some(0);
        crate::db::queries_advanced::save_queue_session(&conn, &session).unwrap();
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
            .unwrap();
    }
    let aside = library.with_extension("aside");
    big_os_kit::file_io::rename(&library, &aside).unwrap();
    std::fs::create_dir(&library).unwrap();

    let journey = Journey::open();
    assert!(journey.shell(|shell| shell.db.is_none()));
    journey.send(AudioShellInput::OpenPaths(vec![opened.clone()]));
    journey.wait_loaded(&opened);
    std::fs::remove_dir(&library).unwrap();
    big_os_kit::file_io::rename(&aside, &library).unwrap();
    journey.send(AudioShellInput::RetryQueueSave);
    journey.wait("library open and queue saved", |shell| {
        shell.db.is_some() && !shell.queue_persistence.unsaved()
    });

    assert_eq!(journey.shell(queued), [kept.clone(), opened]);
    journey.shell(|shell| {
        assert_eq!(shell.queue.current_index(), Some(1));
        let conn = shell.db.as_ref().unwrap().lock().unwrap();
        let saved = load_queue_session(&conn).unwrap().music;
        assert_eq!(saved.tracks.len(), 2);
    });
    journey.send(AudioShellInput::Undo);
    assert_eq!(journey.shell(queued), [kept]);
}

/// Guards: regression: a song opened before its folder was added was said to
/// be outside the library, and one whose record is gone kept the queue from
/// being saved as a playlist.
#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn queue_saves_the_songs_the_library_holds() {
    let dir = tempfile::tempdir().unwrap();
    let [added_later, removed] = ["later.wav", "removed.wav"].map(|n| song(dir.path(), n, 30));
    let journey = Journey::open();
    let db = journey.shell(|shell| shell.db.clone().unwrap());
    let library_song = |path: &str| {
        queries::insert_track(&db.lock().unwrap(), &Track::new_external_path(path)).unwrap()
    };
    let id = library_song(&removed);
    let mut stale = Track::new_external_path(&removed);
    stale.id = id;
    queries::delete_track(&db.lock().unwrap(), id).unwrap();
    journey.send(AudioShellInput::PlaylistTracksForQueue(vec![
        Track::new_external_path(&added_later),
        stale,
    ]));
    let added = library_song(&added_later);
    journey.send(AudioShellInput::PlaylistLibraryDialog(
        PlaylistLibraryDialogOutput::SaveCurrent {
            name: "Journey".into(),
        },
    ));
    journey.wait("answer", |shell| shell.notice.widget().is_revealed());
    let conn = db.lock().unwrap();
    let playlists = queries::get_all_playlists(&conn).unwrap();
    let saved = playlists.iter().find(|playlist| playlist.name == "Journey");
    let saved = saved.map(|playlist| {
        let tracks = queries::get_playlist_tracks(&conn, playlist.id).unwrap();
        queries::delete_playlist(&conn, playlist.id).unwrap();
        tracks.iter().map(|track| track.id).collect::<Vec<_>>()
    });
    queries::delete_track(&conn, added).unwrap();
    assert_eq!(saved, Some(vec![added]));
}

/// Guards: persisted data: a folder added while a scan ran was forgotten when
/// the player closed before the scan ended.
#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn folder_added_during_a_scan_is_saved() {
    let dir = tempfile::tempdir().unwrap();
    let journey = Journey::open();
    let running = Arc::new(library_scan_engine::ScanControl::default());
    journey.shell(|shell| shell.scan_slot.0.replace(Some(running.clone())));
    journey.send(AudioShellInput::Library(
        LibraryPanelOutput::AddWatchFolder {
            path: dir.path().to_owned(),
        },
    ));
    journey.wait("folder waiting", |shell| !shell.folders_waiting.is_empty());
    let watched = || {
        let db = journey.shell(|shell| shell.db.clone().unwrap());
        let conn = db.lock().unwrap();
        queries::get_watch_folders(&conn).unwrap()
    };
    let saved = watched();
    let folder = saved
        .iter()
        .find(|folder| Path::new(&folder.path) == dir.path());
    assert!(folder.is_some());

    // Removed again before its turn, it is neither scanned nor brought back.
    journey.send(AudioShellInput::Library(
        LibraryPanelOutput::RemoveWatchFolder {
            id: folder.unwrap().id,
        },
    ));
    running.finished.store(true, Ordering::Release);
    journey.send(AudioShellInput::LibraryScanFinished(running));
    journey.wait("waiting folder done", |shell| {
        shell.folders_waiting.is_empty() && shell.scan_slot.0.borrow().is_none()
    });
    assert!(watched().is_empty());
}

fn queued(shell: &AudioShell) -> Vec<String> {
    let tracks = shell.queue.tracks().iter();
    tracks.map(|track| track.file_path.clone()).collect()
}

/// Whether `widget` holds a button that reads `label`.
fn has_button(widget: &gtk::Widget, label: &str) -> bool {
    widget
        .downcast_ref::<gtk::Button>()
        .is_some_and(|button| button.label().as_deref() == Some(label))
        || big_gtk_kit::widget_tree::children(widget).any(|child| has_button(&child, label))
}

#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn volume_popover_follows_mute() {
    let journey = Journey::open();
    let bar = journey.shell(|shell| shell.playback_bar.widget().clone().upcast::<gtk::Widget>());
    assert!(!has_button(&bar, "Unmute"));
    let mpv = journey.shell(|shell| shell.mpv.clone().unwrap());
    mpv.toggle_mute();
    journey.wait("the muted popover", |_| has_button(&bar, "Unmute"));
    mpv.toggle_mute();
    journey.wait("the sound back", |_| has_button(&bar, "Mute"));
}

/// Guards: regression: a file opened by another program replaced the queue, and
/// a missing one was called corrupt under the name of the song before it.
#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn opened_files_join_the_queue_and_missing_ones_say_so() {
    let dir = tempfile::tempdir().unwrap();
    let [first, opened] = ["a.wav", "b.wav"].map(|name| song(dir.path(), name, 30));
    let journey = Journey::open();
    journey.play(std::slice::from_ref(&first));
    journey.send(AudioShellInput::MprisCommand(MprisCommand::OpenUri(
        opened.clone(),
    )));
    journey.wait_loaded(&opened);
    assert_eq!(journey.shell(queued), [first, opened]);

    let gone = dir.path().join("gone.wav").to_str().unwrap().to_owned();
    journey.send(AudioShellInput::MprisCommand(MprisCommand::OpenUri(gone)));
    journey.wait("notice", |shell| {
        shell.notice.widget().title().contains("moved or deleted")
    });
    assert_eq!(journey.shell(|shell| shell.np_title.label()), "gone");

    // An address is played, not read as a list on this computer.
    let live = "http://127.0.0.1:9/live.m3u8".to_owned();
    journey.send(AudioShellInput::MprisCommand(MprisCommand::OpenUri(
        live.clone(),
    )));
    journey.wait("the address", |shell| queued(shell).contains(&live));
}

#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn opened_playlist_address_adds_its_entries() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut client in listener.incoming().flatten() {
            let mut request = [0; 4096];
            let read = client.read(&mut request).unwrap_or(0);
            let answer: &[u8] = if request[..read].starts_with(b"GET /day.m3u") {
                "HTTP/1.0 200 OK\r\n\r\n#EXTM3U\n#EXTINF:-1,Rádio Um\none.mp3\ntwo.mp3\nfile:///usr/share/x.mp3\n".as_bytes()
            } else {
                b"HTTP/1.0 404 Not Found\r\n\r\n"
            };
            let _ = client.write_all(answer);
        }
    });
    let journey = Journey::open();
    let open = |name: &str| {
        journey.send(AudioShellInput::MprisCommand(MprisCommand::OpenUri(
            format!("{server}/{name}"),
        )));
    };
    open("day.m3u");
    let songs = ["one.mp3", "two.mp3"].map(|name| format!("{server}/{name}"));
    journey.wait("the list's songs", |shell| queued(shell).ends_with(&songs));
    let names = journey.shell(|shell| -> Vec<_> {
        let tracks = shell.queue.tracks().iter().rev().take(2);
        tracks.map(|track| track.title.clone()).collect()
    });
    assert_eq!(names, [None, Some("Rádio Um".to_owned())]);

    open("gone.pls");
    journey.wait("notice", |shell| {
        let title = shell.notice.widget().title();
        title.contains("could not be opened from the internet")
    });
    assert!(journey.shell(queued).ends_with(&songs));
}

/// Guards: regression: a queued file that a scan then imported had no rating or
/// playlists until the player opened again.
#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn scanned_song_is_the_queued_one() {
    let dir = tempfile::tempdir().unwrap();
    let path = song(dir.path(), "a.wav", 30);
    let journey = Journey::open();
    journey.play(std::slice::from_ref(&path));
    let db = journey.shell(|shell| shell.db.clone().unwrap());
    let id = queries::insert_track(&db.lock().unwrap(), &Track::new_external_path(&path)).unwrap();
    let scan = Arc::new(library_scan_engine::ScanControl::default());
    journey.send(AudioShellInput::LibraryScanFinished(scan));
    journey.wait("library record", |shell| shell.queue.tracks()[0].id == id);
    let other = Track {
        id: id + 1,
        rating: 2,
        ..Track::new_external_path(song(dir.path(), "b.wav", 30))
    };
    journey.send(AudioShellInput::Playlist(PlaylistPanelOutput::RateTrack {
        id,
        rating: 4,
    }));
    journey.send(AudioShellInput::NodeTracksResolved {
        tracks: vec![other],
        play_now: false,
    });
    queries::delete_track(&db.lock().unwrap(), id).unwrap();
    journey.send(AudioShellInput::RecordsRemoved([id].into()));
    let queued = || {
        journey.shell(|shell| {
            let tracks = shell.queue.tracks().iter();
            tracks.map(|t| (t.id, t.rating)).collect::<Vec<_>>()
        })
    };
    assert_eq!(queued(), [(0, 0), (id + 1, 2)]);
    journey.send(AudioShellInput::Undo);
    assert_eq!(queued(), [(0, 0)]);
}

/// Guards: recovery: a saved queue that cannot be read is given up only when
/// the person agrees.
#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn unreadable_queue_is_replaced_once_agreed() {
    use crate::db::queries_advanced::load_queue_session;
    let dir = tempfile::tempdir().unwrap();
    let path = song(dir.path(), "a.wav", 30);
    {
        let conn = crate::db::open_database().unwrap();
        conn.lock()
            .unwrap()
            .execute(
                "INSERT INTO playback_queues (name, current_position) VALUES ('music', 9)
                 ON CONFLICT(name) DO UPDATE SET current_position=9",
                [],
            )
            .unwrap();
    }
    let journey = Journey::open();
    journey.play(std::slice::from_ref(&path));
    let db = journey.shell(|shell| shell.db.clone().unwrap());
    let readable = || load_queue_session(&db.lock().unwrap()).is_ok();
    let answer = |response: &str| {
        journey.send(AudioShellInput::RetryQueueSave);
        wait_dialog(&journey, "question", true);
        let dialog = open_dialog(&journey).unwrap();
        let button = big_gtk_kit::widget_tree::descendants(&dialog)
            .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
            .find(|button| button.label().as_deref() == Some(response));
        button.unwrap().emit_clicked();
        wait_dialog(&journey, "question answered", false);
    };
    answer("Cancel");
    assert!(!readable());
    answer("Start New Queue");
    journey.wait("queue saved", |shell| !shell.queue_persistence.unsaved());
    let saved = load_queue_session(&db.lock().unwrap()).unwrap().music;
    assert_eq!(saved.tracks[0].file_path, path);
}

#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn repeat_and_shuffle_outlive_the_window() {
    let mut journey = Journey::open();
    // The tests before this one share its settings.
    while journey.shell(|shell| shell.queue.repeat()) != RepeatMode::All {
        journey.send(AudioShellInput::Playback(
            AudioPlaybackBarOutput::CycleRepeat,
        ));
    }
    journey.send(AudioShellInput::MprisCommand(MprisCommand::SetShuffle(
        true,
    )));
    journey.player.window.destroy();
    journey.player = crate::open_in_application();
    journey.wait("second player", |shell| shell.queue_ready);
    let kept = journey.shell(|shell| (shell.queue.repeat(), shell.queue.shuffle()));
    assert_eq!(kept, (RepeatMode::All, true));
}

/// The one widget of type `T` in `dialog` that `chosen` accepts.
fn widget_in<T: IsA<gtk::Widget>>(dialog: &adw::Dialog, chosen: impl Fn(&T) -> bool) -> Option<T> {
    big_gtk_kit::widget_tree::subtree(dialog.upcast_ref::<gtk::Widget>())
        .filter_map(|widget| widget.downcast::<T>().ok())
        .find(|widget| chosen(widget))
}

#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn tags_that_are_not_saved_stay_typed() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = song(dir.path(), "a.wav", 1);
    let allow = |mode| {
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(mode)).unwrap();
    };
    let journey = Journey::open();
    journey.shell(|shell| {
        let track = Box::new(Track::new_external_path(&path));
        shell.library.emit(LibraryPanelInput::EditTags(track));
    });
    wait_dialog(&journey, "tag editor", true);
    let dialog = open_dialog(&journey).unwrap();
    let title = widget_in::<adw::EntryRow>(&dialog, |row| row.title() == i18n("Title")).unwrap();
    journey.wait("tags read", |_| title.is_sensitive());
    title.set_text("Typed");
    let save = widget_in::<gtk::Button>(&dialog, |button| {
        button.label().is_some_and(|label| label == i18n("Save"))
    })
    .unwrap();
    let banner = widget_in::<adw::Banner>(&dialog, |_| true).unwrap();

    allow(0o555);
    save.emit_clicked();
    journey.wait("the reason", |_| banner.is_revealed());
    allow(0o755);
    assert!(banner.title().contains("permission"), "{}", banner.title());
    assert!(open_dialog(&journey).is_some() && title.text() == "Typed" && title.is_editable());

    save.emit_clicked();
    wait_dialog(&journey, "tag editor closed", false);
    let saved = crate::library::tags::read_tags(&path).unwrap();
    assert_eq!(saved[TagField::Title as usize], "Typed");
}

#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn scan_tells_how_many_songs_are_gone() {
    let dir = tempfile::tempdir().unwrap();
    let kept = song(dir.path(), "kept.wav", 1);
    let journey = Journey::open();
    let db = journey.shell(|shell| shell.db.clone().unwrap());
    {
        let conn = db.lock().unwrap();
        queries::add_watch_folder(&conn, dir.path().to_str().unwrap()).unwrap();
        // The last one is of a folder no scan reads.
        let gone = ["gone.wav", "gone too.wav"].map(|name| dir.path().join(name));
        for path in gone
            .iter()
            .map(PathBuf::as_path)
            .chain([Path::new("/nonexistent/x.wav")])
        {
            queries::insert_track(&conn, &Track::new_external_path(path.to_str().unwrap()))
                .unwrap();
        }
    }
    journey.send(AudioShellInput::Library(LibraryPanelOutput::ScanNow));
    let notice = journey.shell(|shell| shell.notice.widget().clone());
    journey.wait("notice", |_| notice.is_revealed());
    assert_eq!(
        notice.title(),
        "2 songs of the library were not found on the disk."
    );
    notice.emit_by_name::<()>("button-clicked", &[]);
    wait_dialog(&journey, "review", true);

    let conn = db.lock().unwrap();
    assert!(queries::get_track_by_path(&conn, &kept).unwrap().is_some());
    conn.execute_batch("DELETE FROM watch_folders; DELETE FROM tracks;")
        .unwrap();
}

#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn removed_station_and_podcast_come_back() {
    let journey = Journey::open();
    let notice = journey.shell(|shell| shell.notice.widget().clone());
    let db = journey.shell(|shell| shell.db.clone().unwrap());
    let undo = |what: &str| {
        journey.wait(what, |_| {
            notice.is_revealed() && notice.title() == format!("“{what}” was removed.")
        });
        notice.emit_by_name::<()>("button-clicked", &[]);
    };

    let id = {
        let conn = db.lock().unwrap();
        queries::insert_radio_station(&conn, "Radio Um", "http://a.invalid", "", "").unwrap()
    };
    journey.send(AudioShellInput::Radio(RadioPanelOutput::DeleteStation(id)));
    undo("Radio Um");
    journey.wait("station back", |_| {
        let stations = queries::get_all_radio_stations(&db.lock().unwrap()).unwrap();
        stations.iter().any(|station| station.id == id)
    });

    let url = "http://127.0.0.1:9/feed.xml".to_owned();
    let subscribed = || {
        let urls = crate::library::podcast::load_subscriptions().unwrap().urls;
        urls.contains(&url)
    };
    let panel = journey.shell(|shell| shell.podcast.sender().clone());
    panel.emit(PodcastPanelInput::RefreshFeeds);
    settle(Duration::from_millis(500));
    panel.emit(PodcastPanelInput::Subscribe {
        url: url.clone(),
        title: Some("Feed".into()),
    });
    journey.wait("subscribed", |_| subscribed());
    panel.emit(PodcastPanelInput::Unsubscribe(url.clone()));
    journey.wait("unsubscribed", |_| !subscribed());
    undo("Feed");
    journey.wait("subscribed again", |_| subscribed());

    queries::delete_radio_station(&db.lock().unwrap(), id).unwrap();
    panel.emit(PodcastPanelInput::Unsubscribe(url.clone()));
    journey.wait("left as found", |_| !subscribed());
}

#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn songs_mix_into_the_next() {
    let dir = tempfile::tempdir().unwrap();
    let mut songs = Vec::from(["a.wav", "b.wav"].map(|name| song(dir.path(), name, 6)));
    songs.extend(["c.wav", "d.wav", "e.wav"].map(|name| song(dir.path(), name, 30)));
    super::assert_isolated_home();
    let settings = Settings::for_audio();
    settings.put_int(keys::CROSSFADE_SECONDS, 2);
    let journey = Journey::open();
    // The home is shared: another test may have left the queue repeating.
    journey.send(AudioShellInput::MprisCommand(MprisCommand::SetLoopStatus(
        big_media_app::mpris::LoopStatus::None,
    )));
    journey.send(AudioShellInput::MprisCommand(MprisCommand::SetShuffle(
        false,
    )));
    let mixing = |shell: &AudioShell| shell.mpv.as_ref().unwrap().is_mixing();
    let waits = |shell: &AudioShell| shell.mpv.as_ref().unwrap().waits_to_mix();
    let next = || AudioShellInput::Playback(AudioPlaybackBarOutput::Next);

    journey.play(&songs);
    journey.wait("b.wav ready", waits);
    // The length chosen while a song plays counts for that song.
    settings.put_int(keys::CROSSFADE_SECONDS, 1);
    journey.wait("b.wav ready for a shorter mix", |shell| {
        let mpv = shell.mpv.as_ref().unwrap();
        mpv.mixes_into(&songs[1], 1.0)
    });
    settings.put_int(keys::CROSSFADE_SECONDS, 0);
    journey.wait("no mix", |shell| !waits(shell));
    settings.put_int(keys::CROSSFADE_SECONDS, 2);
    journey.wait("b.wav ready again", waits);
    // The queue changes after mpv took its next song.
    journey.send(AudioShellInput::Playlist(
        PlaylistPanelOutput::RemoveTracks { indices: vec![1] },
    ));
    journey.wait_loaded(&songs[2]);
    journey.wait("a.wav under c.wav", mixing);
    assert!(journey.shell(|shell| shell.is_playing));
    // The song before is still heard: this one starts at once.
    journey.send(next());
    journey.wait_loaded(&songs[3]);
    assert!(!journey.shell(mixing));

    journey.wait("d.wav playing", |shell| {
        shell.mpv.as_ref().unwrap().get_position() > 0.5
    });
    journey.send(next());
    assert_eq!(journey.shell(|shell| shell.current_file.clone()), songs[3]);
    journey.wait_loaded(&songs[4]);
    journey.wait("d.wav under e.wav", mixing);

    // A second Next where only one song is left starts that one.
    journey.play(&songs[3..]);
    journey.wait("d.wav playing again", |shell| {
        shell.current_file == songs[3] && shell.mpv.as_ref().unwrap().get_position() > 0.5
    });
    journey.send(next());
    journey.send(next());
    journey.wait_loaded(&songs[4]);
    assert!(journey.shell(|shell| shell.is_playing));
    // The last song plays to its own end.
    journey.send(AudioShellInput::Playback(
        AudioPlaybackBarOutput::SeekChanged(95.0),
    ));
    journey.wait("stopped", |shell| !shell.is_playing);
    settings.put_int(keys::CROSSFADE_SECONDS, 0);
}

/// Its channels come from the file, read after the queue has started.
#[test]
#[ignore = "requires BIG_MEDIA_TEST_HOME_ISOLATED=1, an isolated home and GTK session"]
fn a_surround_song_is_not_mixed() {
    let dir = tempfile::tempdir().unwrap();
    let first = song(dir.path(), "a.wav", 6);
    let surround = dir.path().join("b.wav");
    let made = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i"])
        .args(["anullsrc=channel_layout=5.1:sample_rate=44100", "-t", "30"])
        .arg(&surround)
        .status()
        .unwrap();
    assert!(made.success());
    let surround = surround.to_str().unwrap().to_owned();
    super::assert_isolated_home();
    let settings = Settings::for_audio();
    settings.put_int(keys::CROSSFADE_SECONDS, 2);
    let journey = Journey::open();
    journey.send(AudioShellInput::MprisCommand(MprisCommand::SetLoopStatus(
        big_media_app::mpris::LoopStatus::None,
    )));
    journey.send(AudioShellInput::OpenPaths(vec![
        first.clone(),
        surround.clone(),
    ]));
    journey.wait_loaded(&first);
    journey.wait("the end of a.wav", |shell| {
        shell.mpv.as_ref().unwrap().get_position() > 4.5 || shell.current_file == surround
    });
    assert_eq!(journey.shell(|shell| shell.current_file.clone()), first);
    journey.wait_loaded(&surround);
    assert!(!journey.shell(|shell| shell.mpv.as_ref().unwrap().is_mixing()));
    settings.put_int(keys::CROSSFADE_SECONDS, 0);
}
