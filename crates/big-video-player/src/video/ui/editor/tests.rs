use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use big_converter_ui::PauseStage;
use big_gtk_kit::widget_tree::descendants;
use big_media_convert::{PREVIEW_VOLUME, Turn};
use big_video_converter::{Begun, Mark, MarkShape, OnTopKind};
use gtk::{gdk, gio};
use relm4::{ComponentController, Controller};
use serde_json::json;

use super::over_picture::box_layer::{Face, Handled, Shown};
use super::over_picture::on_top::Size;
use super::over_picture::overlay_selection::Grasp;
use super::over_picture::title_layer::Touched;
use super::*;

thread_local! {
    /// Whether the list was asked to save the video.
    static SAVED: Cell<bool> = const { Cell::new(false) };
}

/// Have ffmpeg make the file that `arguments` ask for.
pub(super) fn make(arguments: impl FnOnce(&mut Command) -> &mut Command) {
    let mut ffmpeg = Command::new("ffmpeg");
    arguments(ffmpeg.args(["-v", "error", "-nostdin"]));
    assert!(ffmpeg.status().expect("ffmpeg").success());
}

/// Two seconds with black borders of 20 pixels above and below.
fn video(path: &Path) {
    let source = "testsrc2=size=320x160:rate=25:duration=2,pad=320:200:0:20:black";
    make(|ffmpeg| {
        ffmpeg
            .args(["-f", "lavfi", "-i", source])
            .args(["-pix_fmt", "yuv420p", "-c:v", "mpeg4", "-q:v", "2"])
            .arg(path)
    });
}

/// Two words two seconds apart, over one color.
fn speech(path: &Path) {
    let word = "/usr/share/sounds/alsa/Front_Center.wav";
    let sound = "[0:a]apad=pad_dur=2[a];[a][1:a]concat=n=2:v=0:a=1[a]";
    make(|ffmpeg| {
        ffmpeg
            .args(["-i", word, "-i", word])
            .args(["-f", "lavfi", "-i", "color=c=gray:s=160x90:r=25"])
            .args(["-filter_complex", sound, "-map", "2:v", "-map", "[a]"])
            .args(["-c:v", "mpeg4", "-c:a", "flac", "-shortest"])
            .arg(path)
    });
}

fn launch() -> Controller<Editor> {
    // mpv needs the C locale of the test.
    gtk::disable_setlocale();
    gtk::init().expect("GTK");
    adw::init().expect("libadwaita");
    big_media_runtime::app::register_resource_bytes(crate::resources::VIDEO_PLAYER_SHELL);
    let window = Editor::builder().launch(()).detach();
    window.widget().present();
    window
}

/// Have `window` change `video` until its picture is there. Gives what the
/// list took of its changes and what ends them.
fn change(window: &Controller<Editor>, video: Edited) -> (Rc<RefCell<Edited>>, gio::Cancellable) {
    let taken = Rc::new(RefCell::new(video.clone()));
    let over = gio::Cancellable::new();
    let input = window.sender().clone();
    window.emit(Input::Open(Box::new(EditRequest {
        video,
        position: 0.0,
        is_from_list: true,
        save: Box::new(|_| SAVED.set(true)),
        changed: Box::new({
            let taken = Rc::clone(&taken);
            move |changed| _ = taken.replace(changed)
        }),
        home: Box::new(move || {
            let _ = input.send(Input::Start(Box::new(started(|_| {}).0)));
        }),
        closed: Box::new(|| {}),
        over: over.clone(),
    })));
    wait("picture", || {
        let model = window.model();
        model.is_loaded && model.picture.seen(&Edits::NONE).is_some()
    });
    (taken, over)
}

/// The editor of the video at `path`, as [`change`] opens it.
fn edit(path: PathBuf) -> (Controller<Editor>, Rc<RefCell<Edited>>, gio::Cancellable) {
    let window = launch();
    let video = Edited {
        path,
        edits: Edits::NONE,
        joined: None,
        music: None,
        sources: Vec::new(),
    };
    let (taken, over) = change(&window, video);
    (window, taken, over)
}

/// One kept edit, of files that are gone, and what ends the start page.
fn started(begin: impl Fn(Begun) + 'static) -> (StartRequest, gio::Cancellable) {
    let own = json!({"preset": null, "is_trimmed": false, "left_out": []});
    let video = json!({"path": "/gone.mkv", "own": own, "is_forced": false});
    let kept = json!({"id": 7, "changed": 0, "seconds": 2.0, "video": video});
    let over = gio::Cancellable::new();
    let request = StartRequest {
        kept: vec![serde_json::from_value(kept).expect("a kept edit")],
        files: Vec::new(),
        is_from_list: true,
        begin: Box::new(begin),
        forget: Box::new(|_| {}),
        closed: Box::new(|| {}),
        over: over.clone(),
    };
    (request, over)
}

fn wait(what: &str, is_done: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !is_done() {
        assert!(Instant::now() < end, "no {what}");
        while glib::MainContext::default().iteration(false) {}
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
#[ignore = "requires an isolated GTK session, dpdfnet-native and alsa-utils"]
fn pauses_leave_and_come_back() {
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("words.mkv");
    speech(&path);
    let (window, taken, over) = edit(path);
    let cuts = || taken.borrow().edits.cuts.clone();
    window.emit(Input::Use(Tool::Pauses));
    window.emit(Input::Pauses(PauseAct::Find));
    wait("pause", || cuts().len() == 2);
    let gone = cuts()[1].start - cuts()[0].stop;
    assert!((1.5..3.0).contains(&gone), "{:?}", cuts());

    window.emit(Input::Pauses(PauseAct::Undo));
    wait("coming back", || cuts().is_empty());
    window.emit(Input::Pauses(PauseAct::Length(0.5)));
    wait("shorter pauses", || cuts().len() >= 2);
    // A pause brought back by hand is not counted as removed.
    window.emit(Input::Cut(CutAction::Neighbor { forward: true }));
    window.emit(Input::Cut(CutAction::Unmark));
    let leaving = || window.model().marking.marks.leaving();
    wait("one back", || leaving().is_empty());
    let model = window.model();
    assert!(matches!(
        model.pauses.stage(&leaving()),
        PauseStage::Found(_)
    ));
    drop(model);
    over.cancel();
    wait("end", || !window.widget().is_realized());
}

/// Phones store the picture lying and tell how to turn it.
#[test]
#[ignore = "requires an isolated GTK session and home"]
fn kept_crop_shows_in_turned_file() {
    let folder = tempfile::tempdir().expect("folder");
    let [flat, path] = ["flat.mp4", "phone.mp4"].map(|name| folder.path().join(name));
    for (options, input, output) in [
        (&["-f", "lavfi"][..], "testsrc2=s=640x360:d=2", &flat),
        (&["-display_rotation", "90"], flat.to_str().unwrap(), &path),
    ] {
        let codec = if options[0] == "-f" {
            &["-c:v", "libx264"]
        } else {
            &["-c", "copy"]
        };
        make(|ffmpeg| {
            ffmpeg
                .args(options)
                .args(["-i", input])
                .args(codec)
                .arg(output)
        });
    }
    let window = launch();
    let crop = Crop {
        left: 60,
        top: 100,
        width: 200,
        height: 300,
    };
    let video = Edited {
        path,
        edits: Edits {
            crop: Some(crop),
            ..Edits::NONE
        },
        joined: None,
        music: None,
        sources: Vec::new(),
    };
    let (_, over) = change(&window, video);
    let mpv = window.model().mpv().expect("mpv");
    wait("the crop", || {
        mpv.video_display_size()
            .is_some_and(|(width, height)| (width / height - 2.0 / 3.0).abs() < 0.01)
    });
    over.cancel();
    wait("end", || !window.widget().is_realized());
}

/// Every change reaches the list and goes back, those that the rows make in
/// mpv too, and a list that takes no more ends the window.
#[test]
#[ignore = "requires an isolated GTK session and home"]
fn list_takes_every_change() {
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("film.mkv");
    video(&path);
    let (window, taken, over) = edit(path);

    // The second is asked for before the first is there.
    for _ in 0..2 {
        window.emit(Input::Cut(CutAction::SeekBy(0.5)));
    }
    let mpv = window.model().mpv().expect("mpv");
    wait("seek", || (mpv.get_position() - 1.0).abs() < 0.05);

    window.emit(Input::Turn { is_right: true });
    wait("turn", || taken.borrow().edits.turn == Turn::Right);
    window.emit(Input::Use(Tool::Crop));
    window.emit(Input::FindBorders);
    let inside = Some(Crop {
        left: 0,
        top: 20,
        width: 320,
        height: 160,
    });
    wait("borders", || taken.borrow().edits.crop == inside);
    window.emit(Input::Use(Tool::Colors));
    window.emit(Input::Report);
    wait("tool", || {
        let model = window.model();
        model
            .side
            .open()
            .is_some_and(|open| open.tool == Tool::Colors)
    });
    mpv.set_contrast(20);
    wait("contrast", || taken.borrow().edits.look.contrast == 20);
    assert_eq!(taken.borrow().edits.crop, inside);
    for _ in 0..3 {
        window.emit(Input::Undo);
    }
    wait("undoing", || taken.borrow().edits == Edits::NONE);
    wait("video as it came", || mpv.get_contrast() == 0);
    window.emit(Input::Clear);
    window.emit(Input::Redo);
    wait("redoing", || taken.borrow().edits.turn == Turn::Right);

    goes_with_all_it_has(window, &over, mpv);
}

/// Each choice reaches the list and what is heard, and the way of a slider
/// is one step.
#[test]
#[ignore = "requires an isolated GTK session, dpdfnet-native and alsa-utils"]
fn sound_is_made_better() {
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("words.mkv");
    speech(&path);
    let (window, taken, over) = edit(path);
    let edits = || taken.borrow().edits.clone();
    window.emit(Input::Use(Tool::Sound));
    let is_open = || window.model().side.open().is_some();
    wait("the tool", is_open);

    let row = |title: &str| {
        let side = window.model().side.root.clone();
        let mut rows =
            descendants(&side).filter_map(|row| row.downcast::<adw::PreferencesRow>().ok());
        rows.find(|row| row.title() == title).expect("a row")
    };
    let turn = |title: &str, is_on: bool| match row(title).downcast::<adw::ExpanderRow>() {
        Ok(row) => row.set_enable_expansion(is_on),
        Err(row) => row.set_property("active", is_on),
    };
    let noise = i18n("Reduce Background Noise");
    let level = || {
        let row = row(&noise);
        let scale = descendants(&row).find_map(|part| part.downcast::<gtk::Scale>().ok());
        scale.expect("a slider").adjustment()
    };
    turn(&noise, true);
    wait("clean voice", || edits().noise.is_some());
    level().set_value(60.0);
    level().set_value(40.0);
    let strength = || {
        edits()
            .noise
            .map(|noise| (noise.strength, noise.voice_only))
    };
    wait("some noise", || strength() == Some((0.4, None)));
    turn(&i18n("Even Volume"), true);
    wait("quiet words lifted", || edits().compressor == Some(1.0));
    let mpv = window.model().mpv().expect("mpv");
    let goes_through = |name: &str| mpv.command_audio_filter(name, "volume", "1");
    wait("better sound", || goes_through(PREVIEW_VOLUME));

    // Silence between words needs no cleaner voice.
    turn(&noise, false);
    turn(&i18n("Mute When No One Speaks"), true);
    wait("silence", || strength() == Some((0.0, Some(3))));

    for expected in [
        None,
        Some((0.4, None)),
        Some((0.4, None)),
        Some((1.0, None)),
        None,
    ] {
        window.emit(Input::Undo);
        wait("undoing", || strength() == expected);
    }
    assert_eq!(edits(), Edits::NONE);
    wait("the sound as it was", || !goes_through(PREVIEW_VOLUME));
    goes_with_all_it_has(window, &over, mpv);
}

/// Any of the sounds of a video goes to the new file, and one of those of a
/// clip in a film; the first is heard.
#[test]
#[ignore = "requires an isolated GTK session and home"]
fn tracks_of_video_are_chosen() {
    let folder = tempfile::tempdir().expect("folder");
    let [path, other] = ["talk.mkv", "other.mkv"].map(|name| folder.path().join(name));
    video(&other);
    make(|ffmpeg| {
        ffmpeg
            .arg("-i")
            .arg(&other)
            .args(["-f", "lavfi", "-i", "sine=d=2"])
            .args(["-f", "lavfi", "-i", "sine=f=900:d=2"])
            .args(["-map", "0", "-map", "1", "-map", "2", "-c:v", "copy"])
            .args(["-metadata:s:a:0", "title=Microphone"])
            .args(["-metadata:s:a:0", "language=eng", "-c:a", "flac"])
            // Players begin with this one.
            .args(["-disposition:a:0", "0", "-disposition:a:1", "default"])
            .arg(&path)
    });
    Settings::for_video().put_string(keys::AUDIO_OUTPUT, "null");
    let (window, taken, over) = edit(path);
    let left_out = || taken.borrow().edits.left_out.clone();
    let mpv = window.model().mpv().expect("mpv");
    let heard = || {
        let tracks = mpv.get_track_list();
        let mut sounds = tracks.iter().filter(|track| track.track_type == "audio");
        sounds.position(|track| track.selected)
    };
    wait("the first track", || heard() == Some(0));

    window.emit(Input::Use(Tool::Sound));
    wait("the tool", || window.model().side.open().is_some());
    let row = |title: &str| {
        let side = window.model().side.root.clone();
        let mut rows = descendants(&side).filter_map(|row| row.downcast::<adw::ActionRow>().ok());
        rows.find(|row| row.title() == title)
    };
    let press = |title: &str| {
        let row = row(title).expect("a track");
        adw::prelude::ActionRowExt::activate(&row);
    };
    wait("the tracks", || row("Microphone").is_some());
    let first = row("Microphone").expect("the first track");
    let subtitle = first.subtitle().unwrap_or_default();
    assert!(subtitle.starts_with("English, "), "{subtitle}");
    drop(first);
    press("Microphone");
    wait("the other track", || heard() == Some(1));
    wait("the list", || left_out() == [1].into());
    press("Track 2");
    wait("silence", || heard().is_none());
    wait("neither", || left_out() == [1, 2].into());
    for _ in 0..2 {
        window.emit(Input::Undo);
    }
    wait("both tracks", || {
        left_out().is_empty() && heard() == Some(0)
    });

    window.emit(Input::Add(vec![other]));
    wait("a film", || taken.borrow().joined.is_some());
    wait("the tool of a film", || {
        let model = window.model();
        model.side.open().is_some_and(|open| open.is_made_for(true))
    });
    press("Track 2");
    wait("only the second", || left_out() == [1].into());
    wait("the second", || heard() == Some(1));
    press("Microphone");
    wait("only the first", || left_out() == [2].into());
    wait("the first", || heard() == Some(0));
    goes_with_all_it_has(window, &over, mpv);
}

/// It goes where the video goes, and each choice about it reaches the list.
#[test]
#[ignore = "requires an isolated GTK session and home"]
fn music_goes_with_video() {
    let folder = tempfile::tempdir().expect("folder");
    let [path, song] = ["film.mkv", "song.wav"].map(|name| folder.path().join(name));
    video(&path);
    make(|ffmpeg| ffmpeg.args(["-f", "lavfi", "-i", "sine=d=9"]).arg(&song));
    Settings::for_video().put_string(keys::AUDIO_OUTPUT, "null");
    let (window, taken, over) = edit(path);
    window.emit(Input::MusicRead(song, Ok(())));
    let volume = || taken.borrow().music.as_ref().map(|music| music.volume);
    wait("music", || volume() == Some(0.6));
    assert!(window.model().side.shows_music());
    for volume in [0.7, 0.8] {
        window.emit(Input::MusicVolume(volume));
    }
    wait("louder", || volume() == Some(0.8));
    window.emit(Input::Undo);
    wait("one step", || volume() == Some(0.6));

    let heard = || {
        let edited = taken.borrow();
        let music = edited.music.as_ref().expect("music");
        (music.starts, music.ends)
    };
    let total = window.model().total();
    window.emit(Input::MusicFrom(0.5));
    window.emit(Input::MusicUntil(total - 0.5));
    wait("a part", || heard() == (0.5, Some(total - 0.5)));
    // Past the end it goes with the video, however long that gets.
    window.emit(Input::MusicUntil(total + 5.0));
    wait("until the end", || heard() == (0.5, None));
    window.emit(Input::Cut(CutAction::Seek(1.0)));
    let mpv = window.model().mpv().expect("mpv");
    wait("seek", || (mpv.get_position() - 1.0).abs() < 0.05);
    window.emit(Input::Cut(CutAction::TogglePlay));
    let place = || {
        let model = window.model();
        model.song.as_ref().map_or(0.0, Song::place)
    };
    wait("the song", || (0.5..0.9).contains(&place()));
    let kept = taken.borrow().clone();
    window.emit(Input::RemoveMusic);
    wait("none", || volume().is_none());
    assert!(!window.model().side.shows_music() && window.model().song.is_none());
    over.cancel();
    wait("end", || !window.widget().is_realized());

    let window = Editor::builder().launch(()).detach();
    window.widget().present();
    let (_, over) = change(&window, kept);
    wait("the song again", || window.model().song.is_some());
    Settings::for_video().put_string(keys::AUDIO_OUTPUT, "");
    over.cancel();
    wait("end", || !window.widget().is_realized());
}

#[test]
#[ignore = "requires an isolated GTK session and home"]
fn title_shows_in_its_time() {
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("film.mkv");
    video(&path);
    let (window, taken, over) = edit(path);
    let act = |act| window.emit(Input::Title(act));
    let titles = || taken.borrow().edits.titles.clone();
    let seen = || window.model().widgets.titles.places();
    act(TitleAct::Add);
    for text in ["N", "Na", "Natal"] {
        act(TitleAct::Text(text.to_owned()));
    }
    window.emit(Input::Laid(LaidAct::Time(Grasp::Stop, 1.0)));
    wait("title", || {
        let titles = titles();
        titles
            .first()
            .is_some_and(|title| title.text == "Natal" && title.shown.stop == 1.0)
    });
    assert_eq!(seen(), [0]);
    window.emit(Input::Cut(CutAction::Seek(1.25)));
    wait("its end", || seen().is_empty());
    act(TitleAct::Add);
    wait("another", || titles().len() == 2);
    assert_eq!(
        (seen(), window.model().chosen),
        (vec![1], Some(Laid::Title(1)))
    );

    // Chosen from the list, it is gone to.
    window.emit(Input::Laid(LaidAct::Choose(Laid::Title(0))));
    wait("the first", || seen() == [0]);
    act(TitleAct::Touch(Touched::Moved(0, (0.25, 0.75))));
    wait("moved", || titles()[0].center == (0.25, 0.75));
    window.emit(Input::Laid(LaidAct::Remove));
    wait("one less", || titles().len() == 1);
    assert_eq!(window.model().chosen, None);
    // Each word typed is no step of its own.
    for left in [2, 2, 1, 1, 1, 0] {
        window.emit(Input::Undo);
        wait("a step back", || titles().len() == left);
    }
    assert!(!window.model().film.can_undo());
    over.cancel();
    wait("end", || !window.widget().is_realized());
}

/// It shows at once and goes to the list; one that is gone is told of, and
/// the video still shows.
#[test]
#[ignore = "requires an isolated GTK session and home"]
fn file_changes_colors() {
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("film.mkv");
    video(&path);
    // mpv and FFmpeg would take these letters for their own.
    let table = folder.path().join(r"it's a, [table];1:x\y%.cube");
    std::fs::write(&table, format!("LUT_3D_SIZE 2{}", "\n1 0 0".repeat(8))).expect("table");
    let (window, taken, over) = edit(path);
    let mpv = window.model().mpv().expect("mpv");
    let is_shown = || mpv.get_vf().contains(MpvBackend::TABLE_VF_LABEL);
    let told = || {
        let side = window.model().side.root.clone();
        let mut rows = descendants(&side).filter_map(|row| row.downcast::<adw::ActionRow>().ok());
        let row = rows.find(|row| row.title() == i18n("Color File"));
        row.map(|row| row.subtitle().map_or_default(String::from))
    };
    let act = |act| window.emit(Input::Table(act));
    window.emit(Input::Use(Tool::Colors));
    wait("the row", || told().is_some());
    act(TableAct::Read(table.clone(), Ok(())));
    wait("the table", || {
        taken.borrow().edits.look.table.as_ref() == Some(&table) && is_shown()
    });
    assert_eq!(told().as_deref(), Some(r"it's a, [table];1:x\y%.cube"));
    window.emit(Input::Cut(CutAction::Seek(1.0)));
    wait("a picture", || (mpv.get_position() - 1.0).abs() < 0.05);
    // Another level is moved after it, and has it stay.
    mpv.set_contrast(20);
    window.emit(Input::Report);
    wait("contrast", || taken.borrow().edits.look.contrast == 20);
    assert!(taken.borrow().edits.look.table.is_some() && is_shown());

    window.emit(Input::Compare(true));
    wait("it unchanged", || !is_shown());
    window.emit(Input::Compare(false));
    wait("it changed", is_shown);
    act(TableAct::Remove);
    wait("none", || {
        taken.borrow().edits.look.table.is_none() && !is_shown()
    });
    std::fs::remove_file(&table).expect("table");
    window.emit(Input::Undo);
    wait("one that is gone", || {
        taken.borrow().edits.look.table.is_some()
            && told().is_some_and(|told| told != r"it's a, [table];1:x\y%.cube")
    });
    assert!(!is_shown());
    goes_with_all_it_has(window, &over, mpv);
}

#[test]
#[ignore = "requires an isolated GTK session and home"]
fn cover_hides_picture_under_it() {
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("film.mkv");
    video(&path);
    let (window, taken, over) = edit(path);
    let act = |act| window.emit(Input::Cover(act));
    let covers = || taken.borrow().edits.covers.clone();
    let is_hidden = || {
        let mpv = window.model().mpv();
        let vf = mpv.map_or_default(|mpv| mpv.get_vf());
        vf.contains(MpvBackend::COVERS_VF_LABEL)
    };
    act(CoverAct::Add);
    wait("a cover", || covers().len() == 1 && is_hidden());
    assert_eq!(window.model().chosen, Some(Laid::Cover(0)));
    assert_eq!(
        covers()[0].shown.stop,
        window.model().marking.marks.duration()
    );

    // It hides nothing while the hand looks for its place.
    act(CoverAct::Handle(Handled::Grasped(0)));
    wait("a held one", || !is_hidden());
    act(CoverAct::Handle(Handled::Moved(0, [0.0, 0.5, 0.3, 0.2])));
    wait("its place", || {
        is_hidden() && covers()[0].places[0].left == 0.0
    });
    window.emit(Input::Cut(CutAction::Seek(1.0)));
    wait("a second", || window.model().second_of_file() == 1.0);
    act(CoverAct::Handle(Handled::Moved(0, [0.5, 0.5, 0.3, 0.2])));
    wait("another place", || covers()[0].places.len() == 2);
    act(CoverAct::GoToPlace { is_next: false });
    wait("the first place", || {
        let boxes = window.model().widgets.covers.boxes();
        boxes
            .first()
            .is_some_and(|shown| shown.part[0].abs() < 1e-9)
    });

    window.emit(Input::Laid(LaidAct::Time(Grasp::Stop, 1.5)));
    wait("its end", || covers()[0].shown.stop == 1.5);
    window.emit(Input::Cut(CutAction::Seek(1.8)));
    wait("no box", || {
        window.model().widgets.covers.boxes().is_empty()
    });
    window.emit(Input::Laid(LaidAct::Remove));
    wait("none", || covers().is_empty() && !is_hidden());
    for places in [2, 2, 1, 1] {
        window.emit(Input::Undo);
        wait("a step back", || {
            covers()
                .first()
                .is_some_and(|cover| cover.places.len() == places)
        });
    }
    window.emit(Input::Undo);
    wait("nothing", || covers().is_empty() && !is_hidden());
    over.cancel();
    wait("end", || !window.widget().is_realized());
}

#[test]
#[ignore = "requires an isolated GTK session and home"]
fn photo_and_mark_go_on_top() {
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("film.mkv");
    video(&path);
    let photo = folder.path().join("photo.png");
    let pixels = [200, 60, 60].repeat(40 * 30);
    let bytes = glib::Bytes::from_owned(pixels);
    let texture = gdk::MemoryTexture::new(40, 30, gdk::MemoryFormat::R8g8b8, &bytes, 120);
    texture.save_to_png(&photo).expect("a photo");
    let (window, taken, over) = edit(path);
    let act = |act| window.emit(Input::OnTop(act));
    let on_top = || taken.borrow().edits.on_top.clone();
    let boxes = || window.model().widgets.on_top.boxes();
    act(OnTopAct::AddFile(photo));
    wait("a photo", || on_top().len() == 1 && boxes().len() == 1);
    assert_eq!(window.model().chosen, Some(Laid::OnTop(0)));
    assert!(matches!(boxes()[0].face, Face::Photo(_)));
    let [left, top, width, _] = on_top()[0].place;
    assert!(left > 0.5 && top < 0.1 && width < 0.4, "in a corner");
    act(OnTopAct::Size(Size::Whole));
    wait("all of it", || on_top()[0].place == [0.0, 0.0, 1.0, 1.0]);

    act(OnTopAct::AddMark);
    wait("a mark", || on_top().len() == 2 && boxes().len() == 2);
    act(OnTopAct::Rotate { is_right: false });
    act(OnTopAct::Rotate { is_right: false });
    let arrow = |eighths| {
        OnTopKind::Mark(Mark {
            shape: MarkShape::Arrow { eighths },
            color: [224, 27, 36],
        })
    };
    wait("another direction", || on_top()[1].kind == arrow(7));
    act(OnTopAct::Handle(Handled::Moved(1, [0.0, 0.5, 0.25, 0.25])));
    window.emit(Input::Laid(LaidAct::Time(Grasp::Stop, 1.0)));
    wait("its end", || on_top()[1].shown.stop == 1.0);
    window.emit(Input::Cut(CutAction::Seek(1.5)));
    wait("the photo alone", || boxes().len() == 1);

    window.emit(Input::Laid(LaidAct::Remove));
    wait("one less", || on_top().len() == 1);
    for left in [2, 2, 2, 2, 2, 1, 1, 0] {
        window.emit(Input::Undo);
        wait("a step back", || on_top().len() == left);
    }
    assert!(!window.model().film.can_undo());

    // One that is not there says so, and nothing goes on the picture.
    let gone = folder.path().join("gone.png");
    act(OnTopAct::AddFile(gone.clone()));
    wait("the problem", || {
        window.model().stills.problem(&gone).is_some()
    });
    assert!(on_top().is_empty());
    over.cancel();
    wait("end", || !window.widget().is_realized());
}

#[test]
#[ignore = "requires an isolated GTK session and home"]
fn video_on_top_keeps_in_step() {
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("film.mkv");
    video(&path);
    let other = folder.path().join("other.mkv");
    std::fs::copy(&path, &other).expect("another video");
    let (window, taken, over) = edit(path);
    let act = |act| window.emit(Input::OnTop(act));
    let on_top = || taken.borrow().edits.on_top.clone();
    let playing = || window.model().playing_at(0).and_then(Playing::mpv);
    let is_at =
        |second: f64| playing().is_some_and(|mpv| (mpv.get_position() - second).abs() < 0.1);
    let gain = || playing().map(|mpv| mpv.volume_gain());
    window.emit(Input::Cut(CutAction::Seek(0.5)));
    act(OnTopAct::AddFile(other.clone()));
    wait("a video", || on_top().len() == 1);
    assert_eq!(
        on_top()[0].kind,
        OnTopKind::Video {
            path: other,
            from: 0.0,
            volume: 0.0
        }
    );
    let boxes = window.model().widgets.on_top.boxes();
    assert!(matches!(boxes[0].face, Face::Video(_)), "{boxes:?}");
    window.emit(Input::Cut(CutAction::Seek(1.5)));
    wait("a second of it", || is_at(1.0));
    assert_eq!(gain(), Some(-96.0), "silent");
    act(OnTopAct::PlayFrom(0.4));
    wait("a later part of it", || is_at(1.4));

    for level in [0.5, 0.8] {
        act(OnTopAct::Volume(level));
    }
    wait("its sound", || {
        gain().is_some_and(|gain| (gain + 1.94).abs() < 0.01)
    });
    window.emit(Input::Undo);
    window.emit(Input::Undo);
    wait("two steps back", || is_at(1.0));
    window.emit(Input::Laid(LaidAct::Choose(Laid::OnTop(0))));
    window.emit(Input::Laid(LaidAct::Remove));
    wait("none", || {
        on_top().is_empty() && window.model().playing.is_empty()
    });
    over.cancel();
    wait("end", || !window.widget().is_realized());
}

/// A title over the chosen mark leaves a drag to the mark.
#[test]
#[ignore = "requires an isolated GTK session and home"]
fn selected_overlay_drags_from_below() {
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("film.mkv");
    video(&path);
    let (window, taken, over) = edit(path);
    window.emit(Input::OnTop(OnTopAct::AddMark));
    window.emit(Input::Title(TitleAct::Add));
    wait("both", || {
        let taken = taken.borrow();
        taken.edits.titles.len() == 1 && taken.edits.on_top.len() == 1
    });
    let (across, down) = taken.borrow().edits.titles[0].center;
    let is_titles = || {
        let model = window.model();
        let titles = &model.widgets.titles;
        let (width, height) = (f64::from(titles.width()), f64::from(titles.height()));
        titles.contains(across * width, down * height)
    };
    wait("the chosen title", is_titles);
    window.emit(Input::OnTop(OnTopAct::Handle(Handled::Chosen(0))));
    wait("the mark under it", || !is_titles());
    window.emit(Input::Title(TitleAct::Touch(Touched::Chosen(0))));
    wait("the title again", is_titles);
    over.cancel();
    wait("end", || !window.widget().is_realized());
}

#[test]
#[ignore = "requires an isolated GTK session and home"]
fn blue_button_ends_work() {
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("film.mkv");
    video(&path);
    let (window, taken, over) = edit(path);
    let says = || {
        let finish = &window.model().widgets.finish;
        (finish.long.label(), finish.short.label())
    };
    assert_eq!(says().0, "Finish and Return to the List");
    let focus = GtkWindowExt::focus(window.widget());
    assert!(focus.is_none(), "Space plays");
    window.emit(Input::Use(Tool::Colors));
    window.emit(Input::Report);
    let mpv = window.model().mpv().expect("mpv");
    wait("tool", || window.model().side.open().is_some());
    mpv.set_contrast(20);
    window.emit(Input::Cut(CutAction::Seek(0.5)));
    wait("its place", || (mpv.get_position() - 0.5).abs() < 0.1);
    window.emit(Input::Cut(CutAction::Mark));
    window.emit(Input::Cut(CutAction::Seek(1.5)));
    WidgetExt::activate_action(window.widget(), "win.save", None).expect("the action");
    wait("saving", || SAVED.take());
    assert_eq!(taken.borrow().edits.look.contrast, 20);
    let cuts = taken.borrow().edits.cuts.clone();
    assert_eq!(cuts.len(), 1, "the part without its end");
    assert!((cuts[0].stop - 1.5).abs() < 0.01, "{cuts:?}");

    window.emit(Input::News(News {
        name: Some("Natal".to_owned()),
        saving: Saving::Running(0.428),
        is_unkept: true,
        making_way: Some("Easter".to_owned()),
    }));
    wait("news", || says().1 == "42%");
    let leaves = window.model().widgets.making_way.title();
    assert!(leaves.contains("Easter"), "{leaves}");
    let told = window.model().widgets.told.label();
    assert_eq!(told, "The changes could not be saved");
    assert_eq!(says().0, "Saving: 42%");
    assert_eq!(window.model().widgets.title.label(), "Natal");
    window.emit(Input::Finish);
    wait("the dialog", || SAVED.take());
    assert!(window.widget().is_visible());
    goes_with_all_it_has(window, &over, mpv);
}

#[test]
#[ignore = "requires an isolated GTK session and home"]
fn files_added_in_order_keep_it() {
    let folder = tempfile::tempdir().expect("folder");
    let files = [
        "first.mkv",
        "VID_20240103_101010.mkv",
        "VID_20240102_101010.mkv",
    ];
    let [first, newest, older] = files.map(|name| folder.path().join(name));
    for path in [&first, &newest, &older] {
        video(path);
    }
    let (window, taken, over) = edit(first);
    let mpv = window.model().mpv().expect("mpv");
    window.emit(Input::AddInOrder(vec![newest.clone(), older.clone()]));
    wait("files", || taken.borrow().joined.is_some());
    let then: Vec<_> = {
        let taken = taken.borrow();
        let joined = taken.joined.iter().flat_map(|joined| &joined.then);
        joined.map(|clip| clip.path.clone()).collect()
    };
    assert_eq!(then, [newest, older]);
    goes_with_all_it_has(window, &over, mpv);
}

/// Files of a camera come in the order they were made, play as one video and
/// leave in one step.
#[test]
#[ignore = "requires an isolated GTK session and home"]
fn several_files_become_one_video() {
    let folder = tempfile::tempdir().expect("folder");
    let named = |name: &str| folder.path().join(name);
    let (first, later) = (named("first.mkv"), named("VID_20240102_101010.mkv"));
    let photo = named("IMG_20240103_101010.png");
    video(&first);
    video(&later);
    make(|ffmpeg| {
        ffmpeg
            .args(["-f", "lavfi", "-i"])
            .args(["color=c=red:s=90x160", "-frames:v", "1"])
            .arg(&photo)
    });
    let (window, taken, over) = edit(first);
    let mpv = window.model().mpv().expect("mpv");
    let then = || -> Vec<PathBuf> {
        let taken = taken.borrow();
        let joined = taken.joined.iter().flat_map(|joined| &joined.then);
        joined.map(|clip| clip.path.clone()).collect()
    };
    let is_at = |place: usize| {
        let model = window.model();
        model.is_loaded && model.film.place() == place
    };

    window.emit(Input::Add(vec![
        photo.clone(),
        later.clone(),
        named("none"),
    ]));
    wait("files", || then() == [later.clone(), photo.clone()]);
    assert_eq!(taken.borrow().sources.len(), 3);
    assert!(window.model().shows_cards());

    window.emit(Input::Cut(CutAction::SeekBy(1.7)));
    window.emit(Input::Cut(CutAction::TogglePlay));
    wait("second clip", || is_at(1));
    wait("its picture", || !window.model().widgets.cover.is_visible());
    window.emit(Input::Cut(CutAction::SeekBy(1.7)));
    wait("photo", || is_at(2));
    assert!(window.model().is_playing);
    wait("sides of the photo", || {
        window.model().widgets.beside.is_drawn()
    });
    window.emit(Input::ShowFor(3.0));
    window.emit(Input::Cut(CutAction::SeekBy(2.8)));
    wait("last end", || window.model().is_ended);
    window.emit(Input::Cut(CutAction::TogglePlay));
    wait("beginning", || is_at(0) && !mpv.is_paused());

    let time = window.model().bottom.transport.time.entry.clone();
    time.grab_focus();
    time.set_text("0:02,5");
    time.emit_activate();
    wait("time typed", || is_at(1));
    wait("time followed again", || time.text() != "0:02,5");
    drop(time);
    window.emit(Input::Cut(CutAction::Seek(0.0)));
    wait("beginning again", || is_at(0));

    let id = window.model().film.clip(2).id;
    window.emit(Input::MoveClip(id, 0));
    wait("photo first", || taken.borrow().path == photo);
    assert_eq!(taken.borrow().edits.cuts[0].stop, 3.0);
    window.emit(Input::ChooseClip(id, None));
    wait("photo", || is_at(0));
    window.emit(Input::Cut(CutAction::Unmark));
    wait("photo gone", || then() == [later.clone()]);
    for _ in 0..4 {
        window.emit(Input::Undo);
    }
    wait("one video", || taken.borrow().joined.is_none());
    wait("its tray", || window.model().marking.is_open());
    goes_with_all_it_has(window, &over, mpv);
}

/// What goes or greys under the keyboard hands it to what comes next, never
/// to the first button of the window.
#[test]
#[ignore = "requires an isolated GTK session and home"]
fn keyboard_stays_where_it_works() {
    let folder = tempfile::tempdir().expect("folder");
    let files = ["first.mkv", "later.mkv"].map(|name| folder.path().join(name));
    for file in &files {
        video(file);
    }
    let (window, _taken, over) = edit(files[0].clone());
    let mpv = window.model().mpv().expect("mpv");
    window.emit(Input::Add(vec![files[1].clone()]));
    wait("a film", || window.model().shows_cards());
    assert!(window.model().bottom.has_focus());
    let press = |tip: &str| {
        let mut parts = descendants(window.widget());
        let button = parts.find(|part| part.tooltip_text().as_deref() == Some(tip));
        let button = button.and_downcast::<gtk::Button>().expect(tip);
        wait(tip, || button.is_mapped());
        assert!(button.grab_focus(), "{tip}");
        button.emit_clicked();
    };
    let held = || RootExt::focus(window.widget()).expect("a focus");

    press("Move one place later");
    wait("the other place", || window.model().film.place() == 1);
    let tip = held().tooltip_text();
    assert_eq!(tip.as_deref(), Some("Move one place earlier"));

    press("Choose the segments that stay or that leave");
    wait("the tray", || window.model().marking.is_open());
    assert!(window.model().marking.tray.has_focus());
    window.emit(Input::LeaveParts);
    wait("the cards", || window.model().bottom.has_focus());

    window.emit(Input::Use(Tool::Colors));
    let slider = || {
        let content = window.model().side.root.visible_child().expect("a page");
        descendants(&content).find_map(|part| part.downcast::<gtk::Scale>().ok())
    };
    wait("the colors", || slider().is_some());
    let first = slider().expect("a slider");
    assert!(first.grab_focus());
    window.emit(Input::Mirror(true));
    window.emit(Input::Undo);
    wait("the rows made anew", || {
        slider().is_some_and(|slider| slider != first)
    });
    assert_eq!(held(), slider().expect("a slider"));
    goes_with_all_it_has(window, &over, mpv);
}

#[test]
#[ignore = "requires an isolated GTK session and home"]
fn crop_goes_to_all_videos() {
    let folder = tempfile::tempdir().expect("folder");
    let files = ["first.mkv", "later.mkv"].map(|name| folder.path().join(name));
    for file in &files {
        video(file);
    }
    let (window, taken, over) = edit(files[0].clone());
    let mpv = window.model().mpv().expect("mpv");
    window.emit(Input::Add(vec![files[1].clone()]));
    wait("a film", || window.model().shows_cards());
    let crops = || {
        let taken = taken.borrow();
        let then = taken.joined.as_ref().map(|joined| &joined.then[0]);
        (taken.edits.crop, then.and_then(|then| then.edits.crop))
    };
    window.emit(Input::Use(Tool::Crop));
    window.emit(Input::Shape(Some(1.0)));
    wait("a square", || {
        crops()
            .0
            .is_some_and(|crop| (crop.width, crop.height) == (200, 200))
    });
    assert_eq!(crops().1, None);
    window.emit(Input::UseInAll(Tool::Crop));
    wait("two squares", || {
        crops().1.is_some() && crops().0 == crops().1
    });
    window.emit(Input::Undo);
    wait("one square", || crops().1.is_none());
    goes_with_all_it_has(window, &over, mpv);
}

/// What lies over any of the videos is there, is chosen from any of them and
/// is brought to when it shows.
#[test]
#[ignore = "requires an isolated GTK session and home"]
fn videos_are_seen_from_nearer() {
    let folder = tempfile::tempdir().expect("folder");
    let files = ["first.mkv", "later.mkv"].map(|name| folder.path().join(name));
    video(&files[0]);
    make(|ffmpeg| {
        ffmpeg
            .arg("-i")
            .arg(&files[0])
            .args(["-t", "1", "-c", "copy"])
            .arg(&files[1])
    });
    let (window, taken, over) = edit(files[0].clone());
    let mpv = window.model().mpv().expect("mpv");
    let has_bar = || window.model().laid_strip.is_mapped();
    assert!(!has_bar());
    window.emit(Input::OnTop(OnTopAct::AddFile(files[1].clone())));
    let boxes = || window.model().widgets.on_top.boxes();
    let is_video = |shown: &Shown| matches!(shown.face, Face::Video(_));
    wait("a video on top", || boxes().iter().any(is_video));
    wait("its bar over the graph", has_bar);
    let time_on_top = || {
        let edits = window.model().marking.marks.edits();
        (edits.on_top[0].shown.start, edits.on_top[0].shown.stop)
    };
    // The video has 2 seconds, and what lies over it 1.
    window.emit(Input::Laid(LaidAct::TimeInFile(Grasp::All, 9.0)));
    wait("it at the end", || {
        let (start, stop) = time_on_top();
        (start - 1.0).abs() < 0.1 && (stop - 2.0).abs() < 0.1
    });
    window.emit(Input::Add(vec![files[1].clone()]));
    wait("a film", || window.model().shows_cards());

    let is_near = || window.model().bottom.near.root.is_mapped();
    assert!(!is_near());
    let look_closer = |is_on: bool| {
        let model = window.model();
        model.bottom.transport.look_closer.set_active(is_on);
    };
    look_closer(true);
    wait("the row", is_near);
    let is_at = |place: usize| {
        let model = window.model();
        model.is_loaded && model.film.place() == place
    };
    let ids = [0, 1].map(|place| window.model().film.clip(place).id);
    window.model().mpv().expect("mpv").play();
    window.emit(Input::ChooseClip(ids[1], None));
    // As when mpv tells of the first one too late.
    window.emit(Input::Player(PlayerEvent::FileLoaded));
    wait("the second", || window.model().film.place() == 1);
    wait("its picture", || is_at(1));
    let is_still = || window.model().mpv().expect("mpv").is_paused();
    assert!(is_still(), "it would play on to another one");
    let duration = window.model().marking.marks.duration();
    assert!((duration - 1.0).abs() < 0.1, "{duration}");
    window.emit(Input::Title(TitleAct::Add));
    window.emit(Input::Title(TitleAct::Text("Natal".to_owned())));
    let names = || -> Vec<String> {
        descendants(&window.model().bottom.near.timeline)
            .filter_map(|widget| widget.downcast::<gtk::Label>().ok())
            .map(|name| name.label().into())
            .collect()
    };
    wait("all names", || {
        let names = names();
        names.len() == 4 && names.contains(&"Natal".to_owned())
    });

    window.emit(Input::Laid(LaidAct::ChooseIn(ids[0], Laid::OnTop(0))));
    wait("that of the first", || {
        is_at(0) && window.model().chosen == Some(Laid::OnTop(0))
    });
    window.emit(Input::Laid(LaidAct::ChooseIn(ids[1], Laid::Title(0))));
    wait("the title", || {
        is_at(1) && window.model().chosen == Some(Laid::Title(0))
    });
    let shown = || {
        let taken = taken.borrow();
        // The list hears of a change once the changes rest.
        let title = taken.joined.as_ref()?.then[0].edits.titles.first()?;
        Some((title.shown.start, title.shown.stop))
    };
    // The second video begins at 2 seconds of the film.
    for (grasp, told, expected) in [
        (Grasp::Stop, 2.8, (0.0, 0.8)),
        (Grasp::Start, 2.3, (0.3, 0.8)),
        (Grasp::All, 9.0, (0.5, 1.0)),
    ] {
        window.emit(Input::Laid(LaidAct::Time(grasp, told)));
        wait("its time", || {
            shown().is_some_and(|(start, stop)| {
                (start - expected.0).abs() < 0.05 && (stop - expected.1).abs() < 0.05
            })
        });
    }
    look_closer(false);
    wait("the cards", || !is_near());
    // A test beside this one may hold the file of the settings, and the
    // window waits for what was not written.
    wait("the choice written", || {
        let is_written = !Settings::any_unsaved();
        if !is_written {
            let _ = Settings::for_video().request_flush();
        }
        is_written
    });
    goes_with_all_it_has(window, &over, mpv);
}

/// Leaving the video saves it among the recent edits.
#[test]
#[ignore = "requires an isolated GTK session and home"]
fn video_begins_and_is_left() {
    let folder = tempfile::tempdir().expect("folder");
    let named = |name: &str| folder.path().join(name);
    let files = ["VID_20240102_101010.mkv", "VID_20240101_101010.mkv"].map(named);
    for path in &files {
        video(path);
    }
    let window = launch();
    let begun = Rc::new(RefCell::new(None));
    let (request, _) = started({
        let begun = Rc::clone(&begun);
        move |what| _ = begun.replace(Some(what))
    });
    let has_start = || {
        let page = &window.model().start_page;
        page.root.is_mapped() && page.back.is_mapped()
    };
    window.emit(Input::Start(Box::new(request)));
    wait("start page", has_start);
    window.emit(Input::GoOn(7));
    let dialog = || window.widget().visible_dialog();
    wait("what is missing", || dialog().is_some());
    assert!(begun.borrow().is_none());
    dialog().expect("a dialog").force_close();

    window.emit(Input::Add([&files[..], &[named("none")]].concat()));
    wait("video", || begun.borrow().is_some());
    let Some(Begun::New(made)) = begun.take() else {
        panic!("a new video");
    };
    assert_eq!((&made.path, made.sources.len()), (&files[1], 2));
    let (taken, _) = change(&window, *made);
    assert!(!has_start());
    window.emit(Input::Turn { is_right: true });
    window.emit(Input::GoHome);
    wait("start page again", has_start);
    assert_eq!(taken.borrow().edits.turn, Turn::Right);

    let mpv = window.model().mpv().expect("mpv");
    let (mut request, over) = started(|_| {});
    request.kept = vec![request.kept[0].clone(); 24];
    (1..)
        .zip(&mut request.kept)
        .for_each(|(id, edit)| edit.id = id);
    window.emit(Input::Start(Box::new(request)));
    let names_oldest = || window.model().start_page.note.label().contains("gone.mkv");
    wait("which one leaves", names_oldest);
    window.emit(Input::Forgotten(3));
    wait("room for another", || !names_oldest());
    goes_with_all_it_has(window, &over, mpv);
}

/// With photos and videos it goes into the new video, and into the one that
/// is open; alone it begins none.
#[test]
#[ignore = "requires an isolated GTK session and home"]
fn added_song_is_music() {
    let folder = tempfile::tempdir().expect("folder");
    let named = |name: &str| folder.path().join(name);
    let [path, song, other] = ["film.mkv", "song.wav", "other.wav"].map(named);
    video(&path);
    for song in [&song, &other] {
        make(|ffmpeg| ffmpeg.args(["-f", "lavfi", "-i", "sine=d=3"]).arg(song));
    }
    Settings::for_video().put_string(keys::AUDIO_OUTPUT, "null");
    let window = launch();
    let dialog = || window.widget().visible_dialog();
    let (mut request, _) = started(|_| panic!("a video of a song alone"));
    request.files = vec![song.clone()];
    window.emit(Input::Start(Box::new(request)));
    wait("why not", || dialog().is_some());
    dialog().expect("a dialog").force_close();

    let begun = Rc::new(RefCell::new(None));
    let (mut request, _) = started({
        let begun = Rc::clone(&begun);
        move |what| _ = begun.replace(Some(what))
    });
    request.files = vec![song.clone(), path.clone()];
    window.emit(Input::Start(Box::new(request)));
    wait("video", || begun.borrow().is_some());
    let Some(Begun::New(made)) = begun.take() else {
        panic!("a new video");
    };
    assert_eq!((&made.path, made.sources.len()), (&path, 1));
    let heard = |video: &Edited| video.music.as_ref().map(|music| music.path.clone());
    assert_eq!(heard(&made), Some(song));

    let (taken, over) = change(&window, *made);
    window.emit(Input::Add(vec![other.clone()]));
    wait("the other", || {
        heard(&taken.borrow()).as_ref() == Some(&other)
    });
    assert!(taken.borrow().joined.is_none() && dialog().is_none());
    over.cancel();
    wait("end", || !window.widget().is_realized());
}

/// The list takes no more, and every widget of the window goes.
fn goes_with_all_it_has(window: Controller<Editor>, over: &gio::Cancellable, mpv: Arc<MpvBackend>) {
    let root = window.widget().clone();
    let widgets: Vec<_> = std::iter::once(root.clone().upcast())
        .chain(descendants(&root))
        .map(|widget: gtk::Widget| (widget.type_(), widget.downgrade()))
        .collect();
    over.cancel();
    wait("end", || !root.is_realized());
    drop((window, root, mpv));
    let kept = || -> Vec<_> {
        let kept = widgets.iter().filter(|(_, it)| it.upgrade().is_some());
        kept.map(|(kind, _)| *kind).collect()
    };
    let end = Instant::now() + Duration::from_secs(5);
    while !kept().is_empty() && Instant::now() < end {
        glib::MainContext::default().iteration(false);
    }
    assert!(kept().is_empty(), "still here: {:?}", kept());
}
