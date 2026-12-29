use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use big_converter_ui::PauseAct;
use big_converter_ui::waveform::Asked;
use big_gtk_kit::widget_tree::descendants;
use relm4::{ComponentController, Controller};

use super::*;
use crate::sidebar::Change;

fn open_window() -> Controller<Window> {
    gtk::init().expect("GTK");
    adw::init().expect("libadwaita");
    let window = Window::builder().launch(()).detach();
    window.widget().present();
    window
}

/// Run the main loop until `is_done`.
fn wait(window: &Controller<Window>, what: &str, is_done: impl Fn(&Window) -> bool) {
    let started = Instant::now();
    while !is_done(&window.model()) {
        assert!(started.elapsed() < Duration::from_secs(30), "{what}");
        glib::MainContext::default().iteration(false);
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn open(window: &Controller<Window>, paths: &[&Path], marked: Option<(Vec<Cut>, bool)>) {
    window.emit(Input::Open {
        paths: paths.iter().map(|path| (*path).to_owned()).collect(),
        marked,
        has_remote: false,
    });
    wait(window, "inspection", |window| {
        !window.queue.is_empty() && !window.queue.is_reading()
    });
}

fn tone(path: &Path, seconds: u32) {
    let source = format!("sine=duration={seconds}");
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-f", "lavfi", "-i", &source])
        .arg(path)
        .status()
        .expect("ffmpeg");
    assert!(made.success());
}

fn names(folder: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(folder).expect("folder");
    let mut names: Vec<_> = entries
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .into_string()
                .expect("text")
        })
        .collect();
    names.sort_unstable();
    names
}

#[test]
#[ignore = "requires an isolated GTK session"]
fn marked_parts_are_converted_into_one_file() {
    let folder = tempfile::tempdir().expect("folder");
    let song = folder.path().join("song.wav");
    tone(&song, 8);
    let window = open_window();
    let cuts = [(1.0, 2.0), (4.0, 6.0)].map(|(start, stop)| Cut { start, stop });
    open(&window, &[&song], Some((cuts.to_vec(), true)));
    assert!(window.model().session().has_cuts);
    assert!(window.model().applied().joins_cuts);
    WidgetExt::activate_action(window.widget(), "win.convert", None).expect("convert");
    wait(&window, "conversion", |window| {
        window.batch.is_none() && window.widgets.banner.is_revealed()
    });
    assert_eq!(names(folder.path()), ["song.mp3", "song.wav"]);
    let entry = window.model().queue.iter().next().expect("entry");
    assert!(matches!(entry.state().outcome, Some(Ok(_))));
    assert!(entry.state().log.text().starts_with("$ "));
    let title = window.model().widgets.banner.title();
    assert_eq!(title, "1 file converted");
}

#[test]
#[ignore = "requires an isolated GTK session"]
fn what_became_of_the_originals_is_told() {
    let folder = tempfile::tempdir().expect("folder");
    let [cut, whole] = ["cut.wav", "whole.wav"].map(|name| folder.path().join(name));
    tone(&cut, 3);
    tone(&whole, 1);
    let window = open_window();
    let part = Cut {
        start: 1.0,
        stop: 2.0,
    };
    open(&window, &[&cut], Some((vec![part], true)));
    open(&window, &[&whole], None);
    wait(&window, "both", |window| {
        window.queue.len() == 2 && !window.queue.is_reading()
    });
    let removes = |removes: bool| {
        window.emit(Input::SkipsTrash(removes));
        window.emit(Input::RemovesOriginals(removes));
        wait(&window, "the choice", |window| {
            window.choices.removes_originals == removes
        });
    };
    removes(true);
    WidgetExt::activate_action(window.widget(), "win.convert", None).expect("convert");
    wait(&window, "conversion", |window| {
        window.batch.is_none() && window.widgets.banner.is_revealed()
    });
    removes(false);
    assert_eq!(names(folder.path()), ["cut.mp3", "cut.wav", "whole.mp3"]);
    assert_eq!(
        window.model().widgets.banner.title(),
        "2 files converted · 1 original was deleted. 1 original was kept."
    );
}

#[test]
#[ignore = "requires an isolated GTK session"]
fn empty_folder_is_told_until_files_come() {
    let folder = tempfile::tempdir().expect("folder");
    let bare = folder.path().join("bare");
    std::fs::create_dir(&bare).expect("bare folder");
    let song = folder.path().join("song.wav");
    tone(&song, 1);
    let window = open_window();
    window.emit(opened(&[gio::File::for_path(&bare)]));
    let is_told = |window: &Window| window.widgets.notice.widget().is_revealed();
    wait(&window, "the notice", is_told);
    let title = window.model().widgets.notice.widget().title();
    assert_eq!(title, "There is no audio or video in “bare”");
    open(&window, &[&song], None);
    assert!(!is_told(&window.model()));
}

#[test]
#[ignore = "requires an isolated GTK session"]
fn a_refused_file_leaves_nothing_to_join() {
    let folder = tempfile::tempdir().expect("folder");
    let song = folder.path().join("song.wav");
    tone(&song, 1);
    let broken = folder.path().join("broken.mp3");
    std::fs::write(&broken, "nothing").expect("written");
    let window = open_window();
    open(&window, &[&song, &broken], None);
    let model = window.model();
    assert_eq!(model.queue.len(), 1);
    assert!(model.refusals.is_told());
    assert!(!model.widgets.sidebar.can_join());
}

#[test]
#[ignore = "requires an isolated GTK session"]
fn quality_told_for_one_channel_once_read() {
    let folder = tempfile::tempdir().expect("folder");
    let songs = ["one.wav", "two.wav"].map(|name| folder.path().join(name));
    for song in &songs {
        tone(song, 1);
    }
    let window = open_window();
    // The first one is chosen as it is read, which shows everything again.
    for (song, count) in songs.iter().zip(1..) {
        open(&window, &[song], None);
        wait(&window, "reading", |window| {
            window.queue.len() == count && !window.queue.is_reading()
        });
    }
    let model = window.model();
    assert!(
        descendants(model.widgets.sidebar.widget())
            .filter_map(|widget| widget.downcast::<gtk::Label>().ok())
            .any(|label| label.text().ends_with(" in mono"))
    );
}

#[test]
#[ignore = "requires an isolated GTK session"]
fn a_cancelled_conversion_can_be_tried_again() {
    let folder = tempfile::tempdir().expect("folder");
    let song = folder.path().join("song.flac");
    tone(&song, 1200);
    let window = open_window();
    open(&window, &[&song], None);
    WidgetExt::activate_action(window.widget(), "win.convert", None).expect("convert");
    wait(&window, "start", |window| window.batch.is_some());
    assert!(window.model().widgets.band.widget().is_visible());
    assert!(!window.model().widgets.convert.is_visible());
    assert!(!window.model().widgets.sidebar.widget().is_sensitive());
    WidgetExt::activate_action(window.widget(), "win.cancel-conversion", None).expect("cancel");
    wait(&window, "end", |window| window.batch.is_none());
    assert_eq!(names(folder.path()), ["song.flac"]);
    let model = window.model();
    assert!(!model.widgets.band.widget().is_visible());
    assert!(model.widgets.convert.is_sensitive());
    assert!(model.widgets.sidebar.widget().is_sensitive());
    assert!(matches!(model.follow_up, Some(FollowUp::TryAgain(_))));
}

#[test]
#[ignore = "requires an isolated GTK session"]
fn quitting_while_converting_stops_first() {
    let folder = tempfile::tempdir().expect("folder");
    let song = folder.path().join("song.flac");
    tone(&song, 1200);
    let window = open_window();
    open(&window, &[&song], None);
    window.emit(Input::Convert);
    wait(&window, "start", |window| window.batch.is_some());
    WidgetExt::activate_action(window.widget(), "win.quit", None).expect("quit");
    wait(&window, "question", |window| {
        window.root.visible_dialog().is_some()
    });
    assert!(window.widget().is_visible());
    let root = window.widget().clone();
    let question = root.visible_dialog().expect("question");
    descendants(&question)
        .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
        .find(|button| button.label().as_deref() == Some("Stop and Quit"))
        .expect("button")
        .emit_clicked();
    wait(&window, "close", |_| !root.is_visible());
    assert_eq!(names(folder.path()), ["song.flac"]);
}

#[test]
#[ignore = "requires an isolated GTK session"]
fn a_closed_window_goes_on_converting() {
    let folder = tempfile::tempdir().expect("folder");
    let song = folder.path().join("song.flac");
    tone(&song, 600);
    let window = open_window();
    let root = window.widget().clone();
    open(&window, &[&song], None);
    window.emit(Input::Convert);
    wait(&window, "start", |window| window.batch.is_some());
    root.close();
    wait(&window, "closing", |_| !root.is_visible());
    assert!(window.model().batch.is_some());
    wait(&window, "end", |_| {
        !gtk::Window::list_toplevels().contains(root.upcast_ref())
    });
    assert_eq!(names(folder.path()), ["song.flac", "song.mp3"]);
}

/// Without sound: mpv counts the time as if it played.
fn silence(window: &Controller<Window>) {
    window.emit(Input::Output("null/".to_owned()));
}

fn drawn(window: &Window) -> bool {
    let seconds = window.widgets.panel.waveform.seconds();
    window.active.is_some() && (seconds - 3.0).abs() < 0.1
}

#[test]
#[ignore = "requires an isolated GTK session"]
fn the_file_after_the_one_heard_plays_next() {
    let folder = tempfile::tempdir().expect("folder");
    let songs = ["a.wav", "b.wav"].map(|name| folder.path().join(name));
    for song in &songs {
        tone(song, 3);
    }
    let window = open_window();
    silence(&window);
    open(&window, &[&songs[0], &songs[1]], None);
    wait(&window, "waveform", drawn);
    let entries: Vec<_> = window.model().queue.iter().collect();
    assert_eq!(window.model().active.as_ref(), Some(&entries[0]));
    // Most of the first one is passed over.
    window.emit(Input::Bar(BarEvent::Waveform(Asked::Seek(2.5))));
    WidgetExt::activate_action(window.widget(), "win.play-pause", None).expect("play");
    wait(&window, "second file", |window| {
        window.active.as_ref() == Some(&entries[1]) && window.preview.position() > 0.0
    });
    assert!(entries[1].state().is_playing && !entries[0].state().is_playing);
    // The end of the queue is the end.
    window.emit(Input::Bar(BarEvent::Waveform(Asked::Seek(2.5))));
    wait(&window, "end", |window| !window.preview.is_playing());
    assert!(!entries[1].state().is_playing);
}

#[test]
#[ignore = "requires an isolated GTK session"]
fn only_the_marked_parts_are_heard() {
    let folder = tempfile::tempdir().expect("folder");
    let song = folder.path().join("song.wav");
    tone(&song, 3);
    let window = open_window();
    silence(&window);
    let cuts = [(1.0, 1.4), (2.0, 2.4)].map(|(start, stop)| Cut { start, stop });
    open(&window, &[&song], Some((cuts.to_vec(), false)));
    wait(&window, "waveform", drawn);
    window.emit(Input::Bar(BarEvent::PartsOnly(true)));
    window.emit(Input::Bar(BarEvent::PlayPause));
    let heard = std::cell::RefCell::new(Vec::new());
    wait(&window, "end", |window| {
        let position = window.preview.position();
        if window.preview.is_playing() {
            heard.borrow_mut().push(position);
        }
        !heard.borrow().is_empty() && !window.preview.is_playing()
    });
    let heard = heard.into_inner();
    let is_in = |cut: &Cut, position: &f64| (cut.start - 0.05..cut.stop + 0.15).contains(position);
    for cut in &cuts {
        assert!(heard.iter().any(|position| is_in(cut, position)));
    }
    let is_marked = |position: &f64| cuts.iter().any(|cut| is_in(cut, position));
    assert!(heard.iter().all(is_marked), "{heard:?}");
    assert_eq!(window.model().preview.position(), 1.0);
}

#[test]
#[ignore = "requires an isolated GTK session"]
fn what_the_panel_changes_is_heard_saved_and_reset() {
    let folder = tempfile::tempdir().expect("folder");
    let song = folder.path().join("song.wav");
    tone(&song, 3);
    let window = open_window();
    silence(&window);
    open(&window, &[&song], None);
    wait(&window, "waveform", drawn);
    window.emit(Input::Bar(BarEvent::PlayPause));
    window.emit(Input::Bar(BarEvent::Volume(2.0)));
    window.emit(Input::Bar(BarEvent::Speed(0.5)));
    wait(&window, "speed", |window| window.choices.speed == 0.5);
    let started = Instant::now();
    wait(&window, "position", |window| {
        window.preview.position() > 0.5
    });
    // Half a second of the song takes twice as long.
    assert!(started.elapsed() > Duration::from_millis(700));
    assert_eq!(window.model().choices.volume, 2.0);
    window.emit(Input::Reset);
    wait(&window, "reset", |window| window.choices.speed == 1.0);
    assert_eq!(window.model().choices.volume, 1.0);
}

#[test]
#[ignore = "requires an isolated GTK session"]
fn taking_the_heard_file_out_shows_its_neighbor() {
    let folder = tempfile::tempdir().expect("folder");
    let songs = ["a.wav", "b.wav"].map(|name| folder.path().join(name));
    for song in &songs {
        tone(song, 3);
    }
    let window = open_window();
    open(&window, &[&songs[0], &songs[1]], None);
    wait(&window, "waveform", drawn);
    let entries: Vec<_> = window.model().queue.iter().collect();
    window.emit(Input::Entry(EntryAct::Show, entries[1].id()));
    window.emit(Input::Entry(EntryAct::Remove, entries[1].id()));
    wait(&window, "removal", |window| window.queue.len() == 1);
    assert_eq!(window.model().active.as_ref(), Some(&entries[0]));
    window.emit(Input::Clear);
    wait(&window, "nothing", |window| window.active.is_none());
    assert!(!window.model().widgets.panel.widget.is_visible());
}

#[test]
#[ignore = "requires an isolated GTK session"]
fn parts_are_marked_and_taken_away() {
    let folder = tempfile::tempdir().expect("folder");
    let song = folder.path().join("song.wav");
    tone(&song, 3);
    let window = open_window();
    open(&window, &[&song], None);
    wait(&window, "waveform", drawn);
    let cuts = [(0.5, 1.0), (2.0, 2.5)].map(|(start, stop)| Cut { start, stop });
    let marked = Asked::Mark(cuts.to_vec());
    window.emit(Input::Bar(BarEvent::Waveform(marked)));
    window.emit(Input::Bar(BarEvent::Waveform(Asked::Remove(0))));
    wait(&window, "question", |window| {
        window.root.visible_dialog().is_some()
    });
    let entry = window.model().active.clone().expect("entry");
    assert_eq!(entry.state().cuts, cuts);
    let question = window.widget().visible_dialog().expect("question");
    descendants(&question)
        .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
        .find(|button| button.label().as_deref() == Some("Delete"))
        .expect("button")
        .emit_clicked();
    wait(&window, "removal", |_| entry.state().cuts == cuts[1..]);
}

/// Two recorded words, with two seconds between them.
fn words(path: &Path) {
    let word = |name: &str| format!("/usr/share/sounds/alsa/{name}.wav");
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i", &word("Front_Center")])
        .args(["-i", &word("Rear_Left"), "-filter_complex"])
        .arg("[0:a]apad=pad_dur=2[a];[a][1:a]concat=n=2:v=0:a=1")
        .arg(path)
        .status()
        .expect("ffmpeg");
    assert!(made.success());
}

#[test]
#[ignore = "requires an isolated GTK session"]
fn folders_give_the_sounds_in_them() {
    let folder = tempfile::tempdir().expect("folder");
    let below = folder.path().join("a/b");
    std::fs::create_dir_all(&below).expect("folders");
    tone(&below.join("song.ogg"), 1);
    std::fs::write(below.join("notes.txt"), "x").expect("written");
    let window = open_window();
    open(&window, &[folder.path()], None);
    let names: Vec<_> = (window.model().queue.iter())
        .map(|entry| entry.state().path.clone())
        .collect();
    assert_eq!(names, [below.join("song.ogg")]);
}

#[test]
#[ignore = "requires an isolated GTK session, dpdfnet-native and alsa-utils"]
fn pauses_are_removed_and_given_back() {
    let folder = tempfile::tempdir().expect("folder");
    let song = folder.path().join("words.wav");
    words(&song);
    let window = open_window();
    let own = [Cut {
        start: 0.5,
        stop: 1.0,
    }];
    open(&window, &[&song], Some((own.to_vec(), false)));
    window.emit(Input::Sidebar(Event::Change(Change::RemovesCuts(true))));
    window.emit(Input::Sidebar(Event::Change(Change::JoinsCuts(false))));
    let entry = window.model().active.clone().expect("entry");
    let cuts = || entry.state().cuts.clone();
    let find = Input::Sidebar(Event::Pauses(PauseAct::Find));
    let length = |length| Input::Sidebar(Event::Pauses(PauseAct::Length(length)));
    window.emit(find);
    wait(&window, "speech", |_| cuts() != own);
    let speech = cuts();
    assert_eq!(speech.len(), 2, "{speech:?}");
    let pause = speech[1].start - speech[0].stop;
    assert!((1.5..3.0).contains(&pause), "{speech:?}");
    assert!(!window.model().removes_cuts && window.model().applied().joins_cuts);
    // As marked for this once, it is not saved.
    assert!(!window.model().choices.joins_cuts);

    let undo = || Input::Sidebar(Event::Pauses(PauseAct::Undo));
    window.emit(undo());
    wait(&window, "undo", |_| cuts() == own);
    assert!(window.model().removes_cuts && !window.model().applied().joins_cuts);

    window.emit(length(0.5));
    wait(&window, "another length", |_| cuts() != own);
    // Parts the person changed are theirs.
    let id = entry.id();
    window.emit(Input::Parts(id, speech[..1].to_vec()));
    window.emit(undo());
    window.emit(Input::Sidebar(Event::Change(Change::JoinsFiles(true))));
    wait(&window, "messages", |window| window.joins_files);
    assert_eq!(cuts(), speech[..1]);
}
