use std::cell::RefCell;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use big_converter_ui::Shot;
use big_gtk_kit::focus::holds_focus;
use big_gtk_kit::widget_tree::descendants;
use big_media_convert::{Cancel, Crop, Cut, Encoder, Fill, Music, PictureCodec, Turn, VideoSource};
use relm4::{ComponentController, Controller};

use super::*;
use crate::choices::{Limit, Mode};
use crate::controls::Change;
use crate::edits::{EditRequest, News, Saving, StartRequest};
use crate::joined::{Joined, JoinedClip, Shape};
use crate::on_top::{OnTop, OnTopKind};
use crate::plan::Fate;
use crate::to_drive::Drive;

/// Keeps what is asked of it.
const EDITOR: Editor = Editor {
    edit: |_, request| REQUESTED.set(Some(request)),
    start: |_, request| STARTED.set(Some(request)),
    tell: |news| TOLD.set(Some(news)),
};

fn open_window() -> Controller<Window> {
    window_with(EDITOR)
}

/// A window whose videos the processor encodes. The tests of a session
/// share one home.
fn window_with(editor: Editor) -> Controller<Window> {
    let window = window_off_screen(editor);
    window.widget().present();
    window
}

fn window_off_screen(editor: Editor) -> Controller<Window> {
    gtk::init().expect("GTK");
    adw::init().expect("libadwaita");
    let window = Window::builder().launch(editor).detach();
    window.emit(Input::Reset);
    let encoder = Change::new(|choices| choices.encoder = Encoder::Processor);
    window.emit(Input::Sidebar(Event::Change(encoder)));
    window
}

/// Start without what an earlier test left, which the window would offer.
fn forget_earlier_work() {
    Unfinished::open().forget();
    let mut kept = KeptEdits::open();
    for edit in kept.list() {
        kept.forget(edit.id);
    }
}

/// Run the main loop until `is_done`.
fn wait(window: &Controller<Window>, what: &str, is_done: impl Fn(&Window) -> bool) {
    let started = Instant::now();
    while !is_done(&window.model()) {
        assert!(started.elapsed() < Duration::from_secs(60), "{what}");
        glib::MainContext::default().iteration(false);
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn open(window: &Controller<Window>, paths: &[&Path], count: usize) {
    window.emit(Input::Open {
        paths: paths.iter().map(|path| (*path).to_owned()).collect(),
        has_remote: false,
    });
    wait(window, "inspection", |window| {
        window.queue.len() == count && !window.queue.is_pending()
    });
}

fn act(window: &Controller<Window>, name: &str) {
    WidgetExt::activate_action(window.widget(), name, None).expect(name);
}

fn video(path: &Path, codec: &str, seconds: u32) {
    let source = format!("testsrc2=size=320x180:rate=25:duration={seconds}");
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-f", "lavfi", "-i", &source])
        .args(["-pix_fmt", "yuv420p", "-c:v", codec])
        .arg(path)
        .status()
        .expect("ffmpeg");
    assert!(made.success());
}

fn names(folder: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(folder).expect("folder");
    let mut names: Vec<_> = entries
        .map(|entry| {
            let name = entry.expect("entry").file_name();
            name.into_string().expect("text")
        })
        .collect();
    names.sort_unstable();
    names
}

/// The buttons on what is said over the queue.
fn offered(window: &Window) -> Vec<gtk::Button> {
    descendants(&window.widgets.notices)
        .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
        .collect()
}

fn convert_label(window: &Window) -> String {
    window.widgets.convert.label().unwrap_or_default().into()
}

#[test]
#[ignore = "requires an isolated GTK session"]
fn videos_already_as_wanted_are_skipped() {
    let folder = tempfile::tempdir().expect("folder");
    let [ready, old] = ["ready.mp4", "old.avi"].map(|name| folder.path().join(name));
    video(&ready, "libx264", 1);
    video(&old, "mpeg4", 1);
    let window = open_window();
    open(&window, &[&ready, &old], 2);
    assert_eq!(convert_label(&window.model()), "Convert 1 Video");
    let rest = window.model().widgets.foot.rest.label();
    assert_eq!(rest, "1 video stays as it is");
    act(&window, "win.convert");
    wait(&window, "start", |window| window.batch.is_some());
    assert!(window.model().widgets.band.widget().is_visible());
    assert!(!window.model().widgets.sidebar.widget().is_sensitive());
    wait(&window, "end", |window| window.batch.is_none());
    let made = names(folder.path());
    assert_eq!(made, ["old.avi", "old.mp4", "ready.mp4"]);
    let model = window.model();
    assert_eq!(offered(&model).len(), 1, "the folder");
    // What is left already is as wanted.
    assert!(!model.widgets.convert.is_visible());
    let entry = model.queue.iter().nth(1).expect("entry");
    assert!(matches!(entry.state().outcome, Some(Ok(_))));
    assert!(entry.state().took.is_some());
    assert!(entry.state().log.text().starts_with("$ "));
}

#[test]
#[ignore = "requires an isolated GTK session"]
fn extracting_subtitles_keeps_video() {
    let folder = tempfile::tempdir().expect("folder");
    let [film, silent] = ["film.mkv", "silent.mp4"].map(|name| folder.path().join(name));
    video(&silent, "libx264", 2);
    let text = folder.path().join("text.srt");
    std::fs::write(&text, "1\n00:00:00,100 --> 00:00:01,000\nHello\n").expect("written");
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(&silent)
        .arg("-i")
        .arg(&text)
        .args(["-c", "copy"])
        .arg(&film)
        .status()
        .expect("ffmpeg");
    assert!(made.success());
    std::fs::remove_file(&text).expect("removed");
    let window = open_window();
    open(&window, &[&film, &silent], 2);
    let only = Change::new(|choices| choices.only_subtitles = true);
    window.emit(Input::Sidebar(Event::Change(only)));
    wait(&window, "plan", |window| {
        convert_label(window) == "Extract Subtitles"
    });
    let foot = |label: fn(&Widgets) -> gtk::Label| label(&window.model().widgets).label();
    assert_eq!(
        foot(|widgets| widgets.foot.sum.clone()),
        "1 subtitle, as an .srt file"
    );
    assert_eq!(
        foot(|widgets| widgets.foot.rest.clone()),
        "1 video without subtitles"
    );
    act(&window, "win.convert");
    wait(&window, "start", |window| window.batch.is_some());
    wait(&window, "end", |window| window.batch.is_none());
    assert_eq!(
        names(folder.path()),
        ["film.mkv", "film.und.srt", "silent.mp4"]
    );
    let model = window.model();
    let title = model.done.as_ref().and_then(Done::title);
    assert_eq!(title.as_deref(), Some("1 subtitle file is ready"));
    assert!(
        !model.widgets.foot.spare.is_visible(),
        "the film is still needed"
    );
}

/// From the first look at a video to its several files.
#[test]
#[ignore = "requires an isolated GTK session"]
fn size_is_told_before_conversion() {
    let folder = tempfile::tempdir().expect("folder");
    let film = folder.path().join("film.avi");
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-f", "lavfi"])
        .args(["-i", "testsrc2=size=320x180:rate=25:duration=8"])
        .args(["-vf", "noise=all_strength=40:all_flags=t", "-c:v", "mpeg4"])
        .args(["-pix_fmt", "yuv420p", "-q:v", "4"])
        .arg(&film)
        .status()
        .expect("ffmpeg");
    assert!(made.success());
    let window = open_window();
    open(&window, &[&film], 1);
    let entry = window.model().queue.iter().next().expect("entry");
    let text = || entry.state().plan.as_ref().expect("a plan").text.clone();
    let sum = |window: &Window| window.widgets.foot.sum.label();
    assert_eq!(text(), "Becomes MP4 in H.264");
    wait(&window, "estimate", |window| {
        sum(window).ends_with(", less than a minute")
    });
    assert!(text().contains("\u{a0}· about "), "{}", text());
    let limited = Change::new(|choices| {
        choices.limit = Limit::Custom;
        choices.custom_megabytes = 1.5;
    });
    window.emit(Input::Sidebar(Event::Change(limited)));
    let split = |window: &Window| {
        let buttons = descendants(&window.widgets.pages)
            .filter_map(|widget| widget.downcast::<gtk::Button>().ok());
        let is_split = |button: &gtk::Button| {
            let label = button.label().unwrap_or_default();
            label.starts_with("Split into") && button.is_visible()
        };
        buttons.into_iter().find(is_split)
    };
    wait(&window, "offer", |window| split(window).is_some());
    split(&window.model()).expect("the button").emit_clicked();
    wait(&window, "files", |_| {
        text().contains("with your changes\u{a0}· about ")
    });
    assert!(text().ends_with(" files of up to 1.5 MB"), "{}", text());
    assert!(split(&window.model()).is_none());
}

/// Its own options, from the dialog to the new video.
#[test]
#[ignore = "requires an isolated GTK session"]
fn video_can_have_own_options() {
    let folder = tempfile::tempdir().expect("folder");
    let [plain, film] = ["plain.mp4", "film.mkv"].map(|name| folder.path().join(name));
    video(&plain, "libx264", 1);
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(&plain)
        .args(["-f", "lavfi", "-i", "sine=d=1", "-map", "0", "-map", "1"])
        .args(["-map", "1", "-vf", "pad=320:240:0:30:black"])
        .arg(&film)
        .status()
        .expect("ffmpeg");
    assert!(made.success());
    let window = open_window();
    open(&window, &[&film, &plain], 2);
    let entries: Vec<_> = window.model().queue.iter().collect();
    window.emit(Input::Entry(EntryAct::ShowOptions, entries[0].id()));
    let root = window.widget().clone();
    wait(&window, "dialog", |_| root.visible_dialog().is_some());
    let dialog = root.visible_dialog().expect("a dialog");
    let press = |text: &str| {
        let button = descendants(&dialog)
            .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
            .find(|button| {
                let tip = button.tooltip_text();
                tip.or_else(|| button.label())
                    .is_some_and(|name| name == text)
            });
        button.expect(text).emit_clicked();
    };
    let trim = descendants(&dialog).find_map(|widget| widget.downcast::<adw::SwitchRow>().ok());
    let trim = trim.expect("the switch");
    wait(&window, "borders", |_| trim.is_sensitive());
    assert_eq!(trim.subtitle(), Some("From 320×240 to 320×180".into()));
    trim.set_active(true);
    press("Rotate Right");
    wait(&window, "turn", |_| entries[0].state().own.turn.is_some());
    press("Use on the Other Videos");
    wait(&window, "sharing", |window| {
        entries[1].state().inside.is_some() && !window.queue.is_pending()
    });
    let checks = descendants(&dialog).filter_map(|widget| widget.downcast().ok());
    let checks: Vec<gtk::CheckButton> = checks.collect();
    assert_eq!(checks.len(), 2, "one for each sound");
    checks[1].set_active(false);
    wait(&window, "sound", |_| {
        entries[0].state().own.left_out.is_some()
    });
    press("Done");
    wait(&window, "closing", |_| root.visible_dialog().is_none());

    act(&window, "win.convert");
    wait(&window, "start", |window| window.batch.is_some());
    wait(&window, "end", |window| window.batch.is_none());
    let opened = |name: &str| {
        let path = folder.path().join(name);
        VideoSource::open(&path, &Cancel::default()).expect("a new video")
    };
    let film = opened("film.mp4");
    assert_eq!((film.size(), film.sounds().len()), ((180, 320), 1));
    assert_eq!(opened("plain (converted).mp4").size(), (180, 320));
}

/// The typed options, the choices and what is told of the field.
#[test]
#[ignore = "requires an isolated GTK session"]
fn unusable_options_cannot_be_chosen() {
    let window = open_window();
    window.emit(Input::Sidebar(Event::Open(Page::Extra)));
    let root = window.widget().clone();
    let entry = || {
        let dialog = root.visible_dialog()?;
        descendants(&dialog).find_map(|widget| widget.downcast::<gtk::Entry>().ok())
    };
    wait(&window, "dialog", |_| entry().is_some());
    let entry = entry().expect("the field");
    let chosen = |window: &Window| window.choices.options.to_string();
    entry.set_text("-ss 60 -t 30");
    wait(&window, "options", |window| {
        chosen(window) == "-ss 60 -t 30"
    });
    let mut end = entry.text_length().into();
    entry.insert_text(" -i x", &mut end);
    wait(&window, "refusal", |_| entry.has_css_class("error"));
    assert_eq!(chosen(&window.model()), "-ss 60 -t 30");
    // A paste over all of it takes the old text out first.
    entry.set_text("-threads 2");
    wait(&window, "options", |window| chosen(window) == "-threads 2");
    assert_eq!(entry.text(), "-threads 2");
    let other = Change::new(|choices| {
        choices.options = FfmpegOptions::parse("-threads 1").expect("options");
    });
    window.emit(Input::Sidebar(Event::Change(other)));
    wait(&window, "field", |_| entry.text() == "-threads 1");
    assert!(!entry.has_css_class("error"));
}

#[test]
#[ignore = "requires an isolated GTK session"]
fn keys_begin_on_chosen_size() {
    let window = open_window();
    window.emit(Input::Sidebar(Event::Open(Page::Size)));
    let root = window.widget().clone();
    let is_chosen = |focus: gtk::Widget| {
        let choice = focus.downcast::<gtk::CheckButton>();
        choice.is_ok_and(|choice| choice.is_active())
    };
    let focus = || GtkWindowExt::focus(&root);
    wait(&window, "chosen size", |_| focus().is_some_and(is_chosen));
}

/// From its card to the choices, and to the next start.
#[test]
#[ignore = "requires an isolated GTK session"]
fn preset_is_used_until_mode_is_chosen() {
    forget_earlier_work();
    let folder = presets::folder();
    std::fs::create_dir_all(&folder).expect("folder");
    let window = open_window();
    window.emit(Input::Sidebar(Event::Open(Page::Presets)));
    let root = window.widget().clone();
    let cards = || {
        let dialog = root.visible_dialog();
        let widgets = dialog.iter().flat_map(descendants);
        let cards = widgets.filter_map(|widget| widget.downcast::<gtk::FlowBoxChild>().ok());
        cards.collect::<Vec<_>>()
    };
    wait(&window, "cards", |_| !cards().is_empty());
    let bundled = cards().len();
    let text = "[preset]\nname = \"Mine\"\n[video]\ncodec = \"h265\"";
    let own = presets::save(&folder, text, None).expect("saved");
    // The folder is watched, and one's own go first.
    wait(&window, "its card", |_| cards().len() > bundled);
    cards()[0].activate();
    let used = |window: &Window| window.choices.preset.as_ref().map(|used| used.id.clone());
    wait(&window, "use", |window| used(window).is_some());
    assert_eq!(used(&window.model()), Some(own.id.clone()));
    assert_eq!(window.model().choices.codec, Some(PictureCodec::Hevc));
    wait(&window, "closing", |_| root.visible_dialog().is_none());

    let saved = || std::fs::read_to_string(settings_path()).unwrap_or_default();
    wait(&window, "saving", |_| {
        saved().contains(&format!("\"{PRESET}\":\"{}\"", own.id))
    });
    let next = Window::builder().launch(EDITOR).detach();
    assert_eq!(used(&next.model()), Some(own.id.clone()));
    std::fs::remove_file(own.file.expect("its file")).expect("removed");
    let mode = Change::new(|choices| choices.set_mode(Mode::Universal));
    window.emit(Input::Sidebar(Event::Change(mode)));
    wait(&window, "release", |window| used(window).is_none());
    assert_eq!(window.model().choices.codec, Some(PictureCodec::H264));
}

/// As the player hands it over.
#[test]
#[ignore = "requires an isolated GTK session"]
fn edited_video_becomes_what_was_shown() {
    let folder = tempfile::tempdir().expect("folder");
    let ready = folder.path().join("ready.mp4");
    video(&ready, "libx264", 4);
    let window = open_window();
    let edits = Edits {
        turn: Turn::Right,
        cuts: vec![Cut {
            start: 1.0,
            stop: 2.0,
        }],
        crop: Some(Crop {
            left: 0,
            top: 0,
            width: 160,
            height: 180,
        }),
        ..Edits::NONE
    };
    window.emit(Input::OpenEdited(ready, Box::new(edits)));
    wait(&window, "inspection", |window| {
        window.queue.len() == 1 && !window.queue.is_pending()
    });
    let entry = window.model().queue.iter().next().expect("entry");
    let text = entry.state().plan.as_ref().expect("a plan").text.clone();
    assert!(
        text.ends_with("only 0:01\u{a0}· with your changes"),
        "{text}"
    );
    act(&window, "win.convert");
    wait(&window, "start", |window| window.batch.is_some());
    wait(&window, "end", |window| window.batch.is_none());
    let made = folder.path().join("ready (converted).mp4");
    let made = VideoSource::open(&made, &Cancel::default()).expect("a new video");
    assert_eq!(made.size(), (180, 160));
    assert!((made.seconds().expect("a length") - 1.0).abs() < 0.1);
}

#[test]
#[ignore = "requires an isolated GTK session"]
fn ready_video_is_copied_to_folder() {
    let folder = tempfile::tempdir().expect("folder");
    let other = tempfile::tempdir().expect("folder");
    let ready = folder.path().join("ready.mp4");
    video(&ready, "libx264", 1);
    let window = open_window();
    open(&window, &[&ready], 1);
    assert_eq!(convert_label(&window.model()), "Convert Anyway");
    window.emit(Input::Folder(Some(other.path().to_owned())));
    wait(&window, "plan", |window| {
        convert_label(window) == "Copy 1 Video"
    });
    act(&window, "win.convert");
    wait(&window, "end", |window| {
        window.batch.is_none() && !offered(window).is_empty()
    });
    assert_eq!(names(other.path()), ["ready.mp4"]);
}

#[test]
#[ignore = "requires an isolated GTK session"]
fn cancelled_conversion_can_start_again() {
    let folder = tempfile::tempdir().expect("folder");
    let old = folder.path().join("old.avi");
    video(&old, "mpeg4", 600);
    let window = open_window();
    open(&window, &[&old], 1);
    let convert = window.model().widgets.convert.clone();
    assert!(convert.grab_focus());
    act(&window, "win.convert");
    let entry = window.model().queue.iter().next().expect("entry");
    wait(&window, "progress", |_| {
        matches!(entry.state().work, Some(Work::Running(_)))
    });
    let on_queue = || holds_focus(&window.model().widgets.pages);
    assert!(on_queue(), "the button that converts took the focus along");
    let band = window.model().widgets.band.widget().clone();
    assert!(band.child_focus(gtk::DirectionType::TabForward));
    act(&window, "win.cancel-conversion");
    wait(&window, "end", |window| window.batch.is_none());
    assert!(on_queue(), "the button that cancels took the focus along");
    assert_eq!(names(folder.path()), ["old.avi"]);
    let model = window.model();
    assert_eq!(convert_label(&model), "Convert 1 Video");
    assert!(!model.widgets.notices.is_visible());
    assert!(model.widgets.sidebar.widget().is_sensitive());
    assert!(entry.state().work.is_none());
}

#[test]
#[ignore = "requires an isolated GTK session"]
fn stopping_one_video_keeps_others() {
    let folder = tempfile::tempdir().expect("folder");
    let paths = ["long.avi", "waits.avi", "old.avi"].map(|name| folder.path().join(name));
    video(&paths[0], "mpeg4", 600);
    video(&paths[1], "mpeg4", 1);
    video(&paths[2], "mpeg4", 1);
    let window = open_window();
    open(&window, &[&paths[0], &paths[1], &paths[2]], 3);
    act(&window, "win.convert");
    let entries: Vec<_> = window.model().queue.iter().collect();
    wait(&window, "progress", |_| {
        matches!(entries[0].state().work, Some(Work::Running(_)))
    });
    for entry in [&entries[1], &entries[0]] {
        window.emit(Input::Entry(EntryAct::Remove, entry.id()));
    }
    wait(&window, "end", |window| window.batch.is_none());
    let made = ["long.avi", "old.avi", "old.mp4", "waits.avi"];
    assert_eq!(names(folder.path()), made);
    let model = window.model();
    assert_eq!(model.queue.len(), 2, "the one that waited is gone");
    assert_eq!(entries[0].state().fate(), Some(Fate::Converts));
    assert_eq!(convert_label(&model), "Convert 1 Video");
}

#[test]
#[ignore = "requires an isolated GTK session"]
fn originals_leave_when_person_says_so() {
    let folder = tempfile::tempdir().expect("folder");
    let [part, old] = ["part.avi", "old.avi"].map(|name| folder.path().join(name));
    video(&part, "mpeg4", 2);
    video(&old, "mpeg4", 1);
    let window = open_window();
    // Tests have no Trash.
    window.emit(Input::SkipsTrash(true));
    open(&window, &[&old], 1);
    let edits = Edits {
        cuts: vec![Cut {
            start: 0.0,
            stop: 1.0,
        }],
        ..Edits::NONE
    };
    window.emit(Input::OpenEdited(part.clone(), Box::new(edits)));
    wait(&window, "inspection", |window| {
        window.queue.len() == 2 && !window.queue.is_pending()
    });
    assert!(!window.model().widgets.foot.spare.is_visible());
    act(&window, "win.convert");
    wait(&window, "start", |window| window.batch.is_some());
    wait(&window, "end", |window| window.batch.is_none());
    assert!(window.model().widgets.foot.spare.is_visible());

    act(&window, "win.remove-originals");
    let root = window.widget().clone();
    let dialog = || root.visible_dialog().and_downcast::<adw::AlertDialog>();
    wait(&window, "question", |_| dialog().is_some());
    let dialog = dialog().expect("a dialog");
    let checks = descendants(&dialog).filter_map(|widget| widget.downcast().ok());
    let checks: Vec<gtk::CheckButton> = checks.collect();
    let is_active: Vec<_> = checks.iter().map(CheckButtonExt::is_active).collect();
    assert_eq!(is_active, [true, false], "the part is not all of it");
    assert_eq!(dialog.response_label("go"), "Delete 1 Original");
    dialog.emit_by_name_with_details::<()>("response", glib::Quark::from_str("go"), &[&"go"]);
    wait(&window, "removal", |_| names(folder.path()).len() == 3);
    assert_eq!(names(folder.path()), ["old.mp4", "part.avi", "part.mp4"]);
    wait(&window, "the other", |window| {
        window.removing == 0 && window.widgets.foot.spare.is_visible()
    });
    let over = Edits {
        on_top: vec![OnTop {
            kind: OnTopKind::Photo { path: part },
            shown: Cut {
                start: 0.0,
                stop: 1.0,
            },
            place: [0.0, 0.0, 0.5, 0.5],
        }],
        ..Edits::NONE
    };
    let new = folder.path().join("old.mp4");
    window.emit(Input::OpenEdited(new, Box::new(over)));
    wait(&window, "one that needs it", |window| {
        !window.widgets.foot.spare.is_visible()
    });
    window.emit(Input::SkipsTrash(false));
}

/// Guards: recovery: what a person changes while videos are converted keeps
/// its files, in this window or another.
#[test]
#[ignore = "requires an isolated GTK session"]
fn originals_needed_since_start_stay() {
    let folder = tempfile::tempdir().expect("folder");
    let names_of = ["here.avi", "there.avi", "spare.avi"];
    let [here, there, spare] = names_of.map(|name| folder.path().join(name));
    for path in [&here, &there, &spare] {
        video(path, "mpeg4", 20);
    }
    let window = open_window();
    window.emit(Input::SkipsTrash(true));
    window.emit(Input::RemovesOriginals(true));
    open(&window, &[&here, &there, &spare], 3);
    let mut turned = Edits::NONE;
    turned.turn_by_quarter(true);
    let entry = window.model().queue.iter().nth(1).expect("entry");
    entry.update(|state| state.edits = Some(turned.clone()));
    let mut elsewhere = KeptEdits::open();
    let kept = elsewhere.keep(&entry.state()).expect("a name");
    entry.update(|state| state.edits = None);
    wait(&window, "kept edit", |_| {
        let known = KeptEdits::open().list();
        known.iter().any(|edit| edit.id == kept)
    });
    act(&window, "win.convert");
    wait(&window, "start", |window| window.batch.is_some());
    window.emit(Input::OpenEdited(here, Box::new(turned)));
    wait(&window, "end", |window| window.batch.is_none());
    let left = [
        "here.avi",
        "here.mp4",
        "spare.mp4",
        "there.avi",
        "there.mp4",
    ];
    assert_eq!(names(folder.path()), left);
    let done = window.model();
    let done = done.done.as_ref().expect("what it came to");
    assert_eq!((done.gone, done.kept), (1, 2));
    elsewhere.forget(kept);
    window.emit(Input::RemovesOriginals(false));
    window.emit(Input::SkipsTrash(false));
}

#[test]
#[ignore = "requires an isolated GTK session"]
fn video_that_failed_is_tried_again() {
    let folder = tempfile::tempdir().expect("folder");
    let old = folder.path().join("old.avi");
    video(&old, "mpeg4", 1);
    let window = open_window();
    open(&window, &[&old], 1);
    // Something else has the name of the folder.
    let place = folder.path().join("place");
    std::fs::write(&place, "").expect("written");
    window.emit(Input::Folder(Some(place.clone())));
    act(&window, "win.convert");
    wait(&window, "start", |window| window.batch.is_some());
    wait(&window, "failure", |window| window.batch.is_none());
    let entry = window.model().queue.iter().next().expect("entry");
    assert!(matches!(entry.state().outcome, Some(Err(_))));
    std::fs::remove_file(&place).expect("removed");
    std::fs::create_dir(&place).expect("folder");
    offered(&window.model())[0].emit_clicked();
    wait(&window, "start", |window| window.batch.is_some());
    wait(&window, "end", |window| window.batch.is_none());
    assert_eq!(names(&place), ["old.mp4"]);
}

thread_local! {
    static REQUESTED: RefCell<Option<EditRequest>> = const { RefCell::new(None) };
    static STARTED: RefCell<Option<StartRequest>> = const { RefCell::new(None) };
    static TOLD: RefCell<Option<News>> = const { RefCell::new(None) };
}

fn application() -> adw::Application {
    let app = adw::Application::builder()
        .application_id("br.com.biglinux.VideoConverterTest")
        .build();
    app.register(gio::Cancellable::NONE).expect("a session bus");
    app
}

fn requested(window: &Controller<Window>) -> EditRequest {
    wait(window, "request", |_| {
        REQUESTED.with_borrow(Option::is_some)
    });
    REQUESTED.take().expect("a request")
}

#[test]
#[ignore = "requires an isolated GTK session"]
fn editing_alone_shows_list_once_changed() {
    let folder = tempfile::tempdir().expect("folder");
    let old = folder.path().join("old.avi");
    video(&old, "mpeg4", 1);
    let app = application();
    let edit = |window: &Controller<Window>| {
        window.emit(Input::Edit(old.clone(), Box::new(Edits::NONE), 0.5));
        requested(window)
    };
    let off_screen = || {
        let window = window_off_screen(EDITOR);
        window.widget().set_application(Some(&app));
        WidgetExt::realize(window.widget());
        window
    };

    let window = off_screen();
    let request = edit(&window);
    assert_eq!((&request.video.path, request.position), (&old, 0.5));
    (request.closed)();
    wait(&window, "its end", |_| app.windows().is_empty());

    let window = off_screen();
    let request = edit(&window);
    let mut changed = request.video.clone();
    changed.edits.turn_by_quarter(true);
    (request.changed)(changed.clone());
    assert!(!window.widget().is_visible());
    (request.closed)();
    wait(&window, "the list", |window| window.root.is_visible());
    assert_eq!(edit(&window).video.edits, changed.edits);
    assert_eq!(window.model().queue.len(), 1);
}

/// What was marked in the player waits in the editor as what is changed there.
#[test]
#[ignore = "requires an isolated GTK session"]
fn edit_begun_outside_is_kept() {
    let folder = tempfile::tempdir().expect("folder");
    let old = folder.path().join("old.avi");
    video(&old, "mpeg4", 1);
    let app = application();
    let window = window_off_screen(EDITOR);
    window.widget().set_application(Some(&app));
    let kept = || window.model().kept.list();

    window.emit(Input::Edit(old.clone(), Box::new(Edits::NONE), 0.0));
    requested(&window);
    assert!(kept().is_empty(), "nothing is changed in it");
    let mut turned = Edits::NONE;
    turned.turn_by_quarter(true);
    window.emit(Input::Edit(old, Box::new(turned), 0.0));
    requested(&window);
    wait(&window, "keeping", |window| !window.kept.list().is_empty());
    let edits = kept();
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].title(), "old.avi");
    assert_eq!(edits[0].seconds, Some(1.0));
    window.model().queue.iter().for_each(|entry| {
        assert_eq!(entry.state().kept.is_some(), entry.state().is_edited());
    });
    KeptEdits::open().forget(edits[0].id);
    Unfinished::open().forget();
}

/// Before the first change of a video, not once it is kept itself.
#[test]
#[ignore = "requires an isolated GTK session"]
fn editor_hears_which_edit_leaves() {
    let folder = tempfile::tempdir().expect("folder");
    let old = folder.path().join("old.avi");
    video(&old, "mpeg4", 1);
    let mut before = Queue::default();
    let _ = before.add(vec!["/feast.mp4".into()], None);
    let feast = before.iter().next().expect("entry");
    let mut turned = Edits::NONE;
    turned.turn_by_quarter(true);
    feast.update(|state| state.edits = Some(turned));
    let mut elsewhere = KeptEdits::open();
    for _ in 0..24 {
        assert!(elsewhere.keep(&feast.state()).is_some());
    }
    let started = Instant::now();
    while KeptEdits::open().list().len() < 24 {
        assert!(started.elapsed() < Duration::from_secs(5), "not saved");
        std::thread::sleep(Duration::from_millis(5));
    }

    let app = application();
    let window = window_off_screen(EDITOR);
    window.widget().set_application(Some(&app));
    window.emit(Input::Edit(old, Box::new(Edits::NONE), 0.0));
    let request = requested(&window);
    let leaves = || TOLD.with_borrow(|told| told.as_ref().and_then(|news| news.making_way.clone()));
    wait(&window, "the oldest", |_| leaves().is_some());
    assert_eq!(leaves().as_deref(), Some("feast.mp4"));
    let mut changed = request.video.clone();
    changed.edits.turn_by_quarter(true);
    (request.changed)(changed);
    wait(&window, "room", |_| leaves().is_none());
    let left = window.model().kept.list();
    assert_eq!(left.len(), 24);
    assert_eq!(left[0].title(), "old.avi");
    for edit in elsewhere.list().into_iter().chain(left) {
        elsewhere.forget(edit.id);
    }
}

/// What the editor changes counts at once and outlives the window, and the
/// conversion ends the editing.
#[test]
#[ignore = "requires an isolated GTK session"]
fn editor_changes_video_of_list() {
    let folder = tempfile::tempdir().expect("folder");
    let old = folder.path().join("old.avi");
    video(&old, "mpeg4", 1);
    let window = window_with(EDITOR);
    let app = application();
    window.widget().set_application(Some(&app));
    open(&window, &[&old], 1);
    let entry = window.model().queue.iter().next().expect("entry");
    let mirrored = OwnChange::new(|own| own.turn = Some((Turn::None, true)));
    window.emit(Input::ChooseFor(entry.clone(), mirrored));
    window.emit(Input::Entry(EntryAct::Edit, entry.id()));
    let request = requested(&window);
    assert_eq!(request.video.path, old);
    assert!(request.video.edits.is_mirrored);

    let mut changed = request.video.clone();
    changed.edits.turn_by_quarter(true);
    (request.changed)(changed.clone());
    wait(&window, "change", |_| entry.state().edits.is_some());
    assert_eq!(entry.state().changes().edits, changed.edits);
    assert_eq!(entry.state().own.turn, None);
    let next = Window::builder().launch(EDITOR).detach();
    let again = next.model().queue.iter().next().expect("entry");
    assert_eq!(again.state().changes().edits, changed.edits);

    act(&window, "win.convert");
    wait(&window, "start", |window| window.batch.is_some());
    assert!(request.over.is_cancelled());
    wait(&window, "end", |window| window.batch.is_none());
    assert_eq!(window.model().unfinished.rest(), None);
    let made = VideoSource::open(&folder.path().join("old.mp4"), &Cancel::default());
    assert_eq!(made.expect("a new video").size(), (180, 320));
}

/// It is asked for and told of over the editor, which goes on with the
/// video meanwhile; the list never comes up.
#[test]
#[ignore = "requires an isolated GTK session"]
fn editor_saves_video() {
    let folder = tempfile::tempdir().expect("folder");
    let old = folder.path().join("old.avi");
    video(&old, "mpeg4", 8);
    let app = application();
    let window = window_off_screen(EDITOR);
    window.widget().set_application(Some(&app));
    WidgetExt::realize(window.widget());
    window.emit(Input::Edit(old, Box::new(Edits::NONE), 0.0));
    let request = requested(&window);
    assert!(!request.is_from_list);
    let told = || TOLD.with_borrow(|told| told.clone().expect("news"));
    assert_eq!(told().saving, Saving::No);
    let mut changed = request.video.clone();
    changed.edits.turn_by_quarter(true);
    (request.changed)(changed.clone());

    let editor = gtk::Window::new();
    editor.present();
    (request.save)(&editor);
    let shown = || -> Vec<gtk::Widget> {
        let shown = window.model();
        let shown = shown.saving.dialog.as_ref().expect("the dialog").content();
        descendants(&shown).filter(WidgetExt::is_mapped).collect()
    };
    wait(&window, "dialog", |window| window.saving.asked().is_some());
    let button = |text: &str| {
        let buttons = shown().into_iter();
        let mut buttons = buttons.filter_map(|widget| widget.downcast::<gtk::Button>().ok());
        buttons.find(|button| button.label().is_some_and(|label| label == text))
    };
    wait(&window, "plan", |_| {
        button("Save").is_some_and(|save| save.is_sensitive())
    });
    let mut entries = shown().into_iter();
    let name = entries.find_map(|widget| widget.downcast::<gtk::Entry>().ok());
    let name = name.expect("the name");
    assert_eq!(name.text(), "old");
    name.set_text("a/b");
    wait(&window, "refusal", |_| {
        button("Save").is_some_and(|save| !save.is_sensitive())
    });
    name.set_text("Natal");
    window.emit(Input::Save(SaveAct::Typed));
    wait(&window, "name", |_| {
        button("Save").is_some_and(|save| save.is_sensitive())
    });
    button("Save").expect("the button").emit_clicked();
    wait(&window, "start", |_| {
        matches!(told().saving, Saving::Running(_))
    });
    assert_eq!(told().name.as_deref(), Some("Natal"));
    assert!(!request.over.is_cancelled());
    let first = changed.clone();
    changed.edits.turn_by_quarter(true);
    (request.changed)(changed.clone());
    wait(&window, "end", |_| told().saving == Saving::Ready);
    assert!(button("Open Folder").is_some());
    assert_eq!(names(folder.path()), ["Natal.mp4", "old.avi"]);
    let made = VideoSource::open(&folder.path().join("Natal.mp4"), &Cancel::default());
    assert_eq!(first.edits.turn, Turn::Right);
    assert_eq!(made.expect("a new video").size(), (180, 320));

    let stick = tempfile::tempdir().expect("folder");
    let drives = [
        ("STICK", stick.path()),
        ("GONE", Path::new("/run/media/gone")),
    ];
    let drives = drives.map(|(name, folder)| Drive {
        name: name.to_owned(),
        folder: folder.to_owned(),
    });
    window.emit(Input::Save(SaveAct::Drives(drives.to_vec())));
    wait(&window, "drives", |_| button("Copy to GONE").is_some());
    button("Copy to GONE").expect("the button").emit_clicked();
    let told_of = |text: &str| {
        let labels = shown().into_iter();
        let mut labels = labels.filter_map(|widget| widget.downcast::<gtk::Label>().ok());
        labels.any(|label| label.label().starts_with(text))
    };
    wait(&window, "failure", |_| {
        told_of("A file or folder is not there")
    });
    button("Copy to STICK").expect("the button").emit_clicked();
    wait(&window, "copy", |_| told_of("Copied to STICK"));
    assert_eq!(names(stick.path()), ["Natal.mp4"]);
    assert!(!button("Copy to STICK").expect("the button").is_sensitive());
    window.emit(Input::Save(SaveAct::Drives(Vec::new())));
    wait(&window, "ejected", |_| button("Copy to STICK").is_none());
    assert!(told_of("Copied to STICK"));
    assert!(!told_of("Copied to STICK. Eject"));
    window.emit(Input::Save(SaveAct::Drives(drives.to_vec())));
    wait(&window, "another", |_| {
        button("Copy to STICK").is_some_and(|copy| copy.is_sensitive())
    });

    window.emit(Input::Save(SaveAct::Closed));
    wait(&window, "rest", |_| told().saving == Saving::No);
    let entry = window.model().queue.iter().next().expect("entry");
    assert_eq!(entry.state().changes().edits, changed.edits);
    assert!(entry.state().outcome.is_none(), "the last change waits");
    let next = Window::builder().launch(EDITOR).detach();
    let again = next.model().queue.iter().next().expect("entry");
    assert_eq!(again.state().title(), "Natal");
    assert!(!window.widget().is_visible());
    editor.destroy();
}

#[test]
#[ignore = "requires an isolated GTK session"]
fn original_that_stays_is_told_before() {
    let folder = tempfile::tempdir().expect("folder");
    let [whole, part] = ["whole.avi", "part.avi"].map(|name| folder.path().join(name));
    for path in [&whole, &part] {
        video(path, "mpeg4", 2);
    }
    let window = open_window();
    open(&window, &[&whole], 1);
    let cut = Cut {
        start: 0.0,
        stop: 1.0,
    };
    let edits = Edits {
        cuts: vec![cut],
        ..Edits::NONE
    };
    window.emit(Input::OpenEdited(part, Box::new(edits)));
    let told = || {
        let labels = descendants(window.widget()).filter_map(|one| one.downcast().ok());
        let is_it = |one: &gtk::Label| one.is_mapped() && one.label().contains("will stay");
        labels.filter(is_it).count()
    };
    wait(&window, "both", |window| {
        window.queue.len() == 2 && !window.queue.is_pending()
    });
    assert_eq!(told(), 0);
    window.emit(Input::RemovesOriginals(true));
    wait(&window, "the one that is cut", |_| told() == 1);
    window.emit(Input::RemovesOriginals(false));
    wait(&window, "none", |_| told() == 0);
    window.emit(Input::Clear);
    wait(&window, "nothing left", |window| window.queue.is_empty());
}

/// Its files stay, and the next window has it with all of them.
#[test]
#[ignore = "requires an isolated GTK session"]
fn editor_joins_videos() {
    let folder = tempfile::tempdir().expect("folder");
    let [old, other] = ["old.avi", "other.avi"].map(|name| folder.path().join(name));
    for path in [&old, &other] {
        video(path, "mpeg4", 1);
    }
    let window = window_with(EDITOR);
    let app = application();
    window.widget().set_application(Some(&app));
    open(&window, &[&old], 1);
    let entry = window.model().queue.iter().next().expect("entry");
    window.emit(Input::RemovesOriginals(true));
    window.emit(Input::Entry(EntryAct::Edit, entry.id()));
    let request = requested(&window);
    let source = VideoSource::open(&other, &Cancel::default()).expect("a source");
    let sources = [&request.video.sources[..], &[Arc::new(source)]].concat();
    let joined = Joined {
        shape: Shape::Tall,
        fill: Fill::Whole,
        then: vec![JoinedClip {
            path: other,
            edits: Edits::NONE,
            fill: Fill::Covering,
        }],
    };
    let song = folder.path().join("song.wav");
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-f", "lavfi", "-i", "sine=d=1"])
        .arg(&song)
        .status()
        .expect("ffmpeg");
    assert!(made.success());
    let music = Music {
        path: song,
        volume: 0.6,
        is_lower_under_voices: true,
        repeats: true,
        starts: 0.0,
        ends: None,
    };
    (request.changed)(Edited {
        joined: Some(joined.clone()),
        music: Some(music.clone()),
        sources,
        ..request.video.clone()
    });
    wait(&window, "change", |_| entry.state().is_edited());
    assert_eq!(entry.state().title(), "old.avi and 1 more");
    assert_eq!(entry.state().seconds(), Some(2.0));
    let next = Window::builder().launch(EDITOR).detach();
    wait(&next, "inspection", |window| !window.queue.is_pending());
    let again = next.model().queue.iter().next().expect("entry");
    let kept = again.state().changes();
    assert_eq!((kept.joined, kept.music), (Some(joined), Some(music)));
    assert_eq!(again.state().seconds(), Some(2.0));

    act(&window, "win.convert");
    wait(&window, "start", |window| window.batch.is_some());
    wait(&window, "end", |window| window.batch.is_none());
    let files = ["old.avi", "old.mp4", "other.avi", "song.wav"];
    assert_eq!(names(folder.path()), files);
    let made = VideoSource::open(&folder.path().join("old.mp4"), &Cancel::default());
    let made = made.expect("a new video");
    assert_eq!(made.sounds().len(), 1);
    assert_eq!((made.size(), made.seconds()), ((180, 320), Some(2.0)));
}

#[test]
#[ignore = "requires an isolated GTK session"]
fn row_shows_first_file_as_edited() {
    let folder = tempfile::tempdir().expect("folder");
    let [old, photo] = ["old.avi", "photo.jpg"].map(|name| folder.path().join(name));
    video(&old, "mpeg4", 1);
    let red = "color=c=red:s=160x90";
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-f", "lavfi", "-i", red])
        .args(["-frames:v", "1"])
        .arg(&photo)
        .status()
        .expect("ffmpeg");
    assert!(made.success());
    let window = window_with(EDITOR);
    let app = application();
    window.widget().set_application(Some(&app));
    open(&window, &[&old], 1);
    let picture = |window: &Window| {
        let mut pictures =
            descendants(&window.widgets.pages).filter_map(|widget| widget.downcast::<Shot>().ok());
        pictures.find_map(|shot| shot.picture())
    };
    wait(&window, "the video", |window| picture(window).is_some());
    let before = picture(&window.model());
    let entry = window.model().queue.iter().next().expect("entry");
    window.emit(Input::Entry(EntryAct::Edit, entry.id()));
    let request = requested(&window);
    let source = VideoSource::open(&photo, &Cancel::default()).expect("a source");
    let mut edited = Edited {
        path: photo,
        edits: Edits::NONE,
        joined: Some(Joined {
            shape: Shape::Wide,
            fill: Fill::Whole,
            then: Vec::new(),
        }),
        music: None,
        sources: vec![Arc::new(source)],
    };
    (request.changed)(edited.clone());
    wait(&window, "the photo", |window| {
        picture(window).is_some_and(|now| Some(now) != before)
    });
    edited.edits.turn = Turn::Right;
    (request.changed)(edited);
    wait(&window, "the photo turned", |window| {
        picture(window).is_some_and(|now| now.intrinsic_aspect_ratio() < 1.0)
    });
}

/// What was edited one day is there on another, in the list or not, until
/// the person deletes it.
#[test]
#[ignore = "requires an isolated GTK session"]
fn saved_edit_can_be_resumed() {
    forget_earlier_work();
    let folder = tempfile::tempdir().expect("folder");
    let [old, other] = ["old.avi", "other.avi"].map(|name| folder.path().join(name));
    for path in [&old, &other] {
        video(path, "mpeg4", 1);
    }
    let app = application();
    let started = |window: &Controller<Window>| {
        window.widget().set_application(Some(&app));
        window.emit(Input::Start(Vec::new()));
        wait(window, "start", |_| STARTED.with_borrow(Option::is_some));
        STARTED.take().expect("the start page")
    };
    let window = window_with(EDITOR);
    let start = started(&window);
    assert_eq!(start.kept, []);
    let sources = [&old, &other]
        .map(|path| Arc::new(VideoSource::open(path, &Cancel::default()).expect("a source")));
    let made = Edited {
        path: old,
        edits: Edits::NONE,
        joined: Some(Joined {
            shape: Shape::Wide,
            fill: Fill::Whole,
            then: vec![JoinedClip {
                path: other,
                edits: Edits::NONE,
                fill: Fill::Whole,
            }],
        }),
        music: None,
        sources: sources.to_vec(),
    };
    (start.begin)(Begun::New(Box::new(made.clone())));
    let request = requested(&window);
    assert!(request.video.is_same(&made));
    let mut turned = made;
    turned.edits.turn_by_quarter(true);
    (request.changed)(turned.clone());
    (request.home)();
    let kept = started(&window).kept;
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].title(), "old.avi and 1 more");
    assert_eq!(kept[0].seconds, Some(2.0));

    window.emit(Input::Clear);
    let next = window_with(EDITOR);
    let start = started(&next);
    assert_eq!(start.kept, kept);
    for _ in 0..2 {
        (start.begin)(Begun::Kept(kept[0].id));
        assert!(requested(&next).video.is_same(&turned));
    }
    assert_eq!(next.model().queue.len(), 1);
    (start.forget)(kept[0].id);
    assert_eq!(started(&next).kept, []);
    let entry = next.model().queue.iter().next().expect("entry");
    assert!(entry.state().is_edited(), "the list still has it");
}

/// A window that opens while the conversion runs sees what one after it was
/// killed would.
#[test]
#[ignore = "requires an isolated GTK session"]
fn what_conversion_left_is_offered_again() {
    let folder = tempfile::tempdir().expect("folder");
    let [old, long] = ["old.avi", "long.avi"].map(|name| folder.path().join(name));
    video(&old, "mpeg4", 1);
    video(&long, "mpeg4", 600);
    let window = open_window();
    open(&window, &[&old, &long], 2);
    let entries: Vec<_> = window.model().queue.iter().collect();
    let turned = OwnChange::new(|own| own.turn = Some((Turn::Right, false)));
    window.emit(Input::ChooseFor(entries[1].clone(), turned));
    act(&window, "win.convert");
    wait(&window, "the first video", |_| {
        matches!(entries[1].state().work, Some(Work::Running(_)))
    });
    wait(&window, "saving", |_| {
        let rest = Unfinished::open().rest();
        rest.is_some_and(|rest| (rest.ready, rest.left.len()) == (1, 1))
    });

    let next = Window::builder().launch(EDITOR).detach();
    wait(&next, "inspection", |window| !window.queue.is_pending());
    let left: Vec<_> = next.model().queue.iter().collect();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].state().path, long);
    assert_eq!(left[0].state().own, entries[1].state().own);
    let buttons = offered(&next.model());
    assert_eq!(buttons[0].label().as_deref(), Some("Continue"));
    assert!(buttons[0].is_sensitive());

    window.emit(Input::StopAndQuit);
    wait(&window, "end", |window| window.batch.is_none());
    let rest = window.model().unfinished.rest();
    assert_eq!(rest.map(|rest| (rest.ready, rest.left.len())), Some((1, 1)));

    buttons[0].emit_clicked();
    wait(&next, "start", |window| window.batch.is_some());
    act(&next, "win.cancel-conversion");
    wait(&next, "end", |window| window.batch.is_none());
    assert_eq!(next.model().unfinished.rest(), None);
}

#[test]
#[ignore = "requires an isolated GTK session"]
fn waiting_edits_survive_other_conversions() {
    let folder = tempfile::tempdir().expect("folder");
    let [long, other, gone] =
        ["long.avi", "other.avi", "gone.avi"].map(|name| folder.path().join(name));
    for (path, seconds) in [(&long, 600), (&other, 1), (&gone, 1)] {
        video(path, "mpeg4", seconds);
    }
    let window = open_window();
    for path in [&long, &other, &gone] {
        let mut edits = Edits::NONE;
        edits.turn_by_quarter(true);
        window.emit(Input::OpenEdited(path.clone(), Box::new(edits)));
    }
    wait(&window, "inspection", |window| {
        window.queue.len() == 3 && !window.queue.is_pending()
    });
    let entries: Vec<_> = window.model().queue.iter().collect();
    let left = || {
        let rest = Unfinished::open().rest();
        let left = rest.into_iter().flat_map(|rest| rest.left);
        left.map(|left| left.path).collect::<Vec<_>>()
    };
    let converted = [&entries[0], &entries[2]].map(Clone::clone).to_vec();
    window.emit(Input::TryAgain(converted));
    wait(&window, "start", |window| window.batch.is_some());
    window.emit(Input::Entry(EntryAct::Remove, entries[2].id()));
    wait(&window, "saving", |_| {
        left() == [long.clone(), other.clone()]
    });
    window.emit(Input::StopAndQuit);
    wait(&window, "end", |window| window.batch.is_none());
    assert_eq!(left(), [long, other]);
    Unfinished::open().forget();
    wait(&window, "saving", |_| left().is_empty());
}

/// A video changed another day and added again is offered as it was.
#[test]
#[ignore = "requires an isolated GTK session"]
fn changes_of_another_day_are_offered() {
    let folder = tempfile::tempdir().expect("folder");
    let [changed, plain] = ["changed.avi", "plain.avi"].map(|name| folder.path().join(name));
    for path in [&changed, &plain] {
        video(path, "mpeg4", 1);
    }
    let window = open_window();
    let mut edits = Edits::NONE;
    edits.turn_by_quarter(true);
    window.emit(Input::OpenEdited(changed.clone(), Box::new(edits.clone())));
    wait(&window, "inspection", |window| {
        window.queue.len() == 1 && !window.queue.is_pending()
    });
    let entry = window.model().queue.iter().next().expect("a video");
    window.emit(Input::Edited(entry.id(), Box::new(entry.state().changes())));
    wait(&window, "keeping", |_| entry.state().kept.is_some());
    let kept = entry.state().kept;
    window.emit(Input::Entry(EntryAct::Remove, entry.id()));
    wait(&window, "removal", |window| window.queue.is_empty());

    open(&window, &[&plain], 1);
    assert!(!window.model().widgets.notices.is_visible());
    open(&window, &[&changed], 2);
    assert!(window.model().widgets.notices.is_visible());
    let entry = window.model().queue.iter().last().expect("a video");
    assert_eq!(entry.state().edits, None);
    window.emit(Input::ChangeAgain);
    wait(&window, "changes", |_| entry.state().edits.is_some());
    assert_eq!(entry.state().edits, Some(edits));
    assert_eq!(entry.state().kept, kept);
    assert!(!window.model().widgets.notices.is_visible());

    window.emit(Input::Forget(kept.expect("a name")));
    Unfinished::open().forget();
    wait(&window, "saving", |_| entry.state().kept.is_none());
}

#[test]
#[ignore = "requires an isolated GTK session"]
fn missing_videos_are_reported() {
    let folder = tempfile::tempdir().expect("folder");
    let gone = folder.path().join("gone.avi");
    video(&gone, "mpeg4", 1);
    let window = open_window();
    open(&window, &[&gone], 1);
    let entries: Vec<_> = window.model().queue.iter().collect();
    Unfinished::open().keep(&Rest::edited(&entries));
    wait(&window, "saving", |_| Unfinished::open().rest().is_some());
    std::fs::remove_file(&gone).expect("removed");

    let next = Window::builder().launch(EDITOR).detach();
    assert!(next.model().is_resumed);
    wait(&next, "refusal", |window| window.queue.is_empty());
    assert!(!next.model().widgets.notices.is_visible());
    assert!(
        Unfinished::open().rest().is_some(),
        "the drive may come back"
    );

    // The windows of the other tests open with what is left.
    Unfinished::open().forget();
    wait(&next, "saving", |_| Unfinished::open().rest().is_none());
}

#[test]
#[ignore = "requires an isolated GTK session"]
fn folders_give_videos_in_them() {
    let folder = tempfile::tempdir().expect("folder");
    let below = folder.path().join("a/b");
    std::fs::create_dir_all(&below).expect("folders");
    std::fs::create_dir(folder.path().join("empty")).expect("folder");
    video(&below.join("old.avi"), "mpeg4", 1);
    std::fs::write(below.join("notes.txt"), "x").expect("written");
    let window = open_window();
    open(&window, &[folder.path()], 1);
    assert!(!window.model().widgets.notices.is_visible());
    window.emit(Input::Open {
        paths: vec![folder.path().join("empty")],
        has_remote: false,
    });
    wait(&window, "notice", |window| {
        window.widgets.notices.is_visible()
    });
    assert_eq!(window.model().queue.len(), 1);
}

#[test]
#[ignore = "requires an isolated GTK session"]
fn closed_window_goes_on_converting() {
    let folder = tempfile::tempdir().expect("folder");
    let old = folder.path().join("old.avi");
    video(&old, "mpeg4", 120);
    let window = open_window();
    let root = window.widget().clone();
    open(&window, &[&old], 1);
    act(&window, "win.convert");
    wait(&window, "start", |window| window.batch.is_some());
    root.close();
    wait(&window, "closing", |_| !root.is_visible());
    assert!(window.model().batch.is_some());
    wait(&window, "end", |_| {
        !gtk::Window::list_toplevels().contains(root.upcast_ref())
    });
    assert_eq!(names(folder.path()), ["old.avi", "old.mp4"]);
}
