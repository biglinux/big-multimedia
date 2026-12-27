//! The converter in the program it shares with the video player: the command
//! it answers to, and its one window.

use std::ffi::{CStr, OsStr};
use std::path::{Path, PathBuf};

use adw::prelude::*;
use big_converter_ui::{Key, OnlyWindow};
use big_media_data::i18n::gettext_noop;
use big_media_runtime::app::{AboutDialogConfig, name_window, register_resource_bytes};
use gtk::gio;
use relm4::Component;

use crate::edits::{Editor, Edits};
use crate::window::{Input, SaveAct, Window};

/// The command that opens the converter: a second name of the player's program.
const COMMAND: &str = "big-video-converter-gui";
/// Names the desktop entry.
const APP_ID: &CStr = c"br.com.biglinux.converter";
/// Shows the window: what a click on a notification does.
pub(crate) const SHOW_ACTION: &str = "show-video-converter";
/// Shows the editor with the video that was saved from there.
pub(crate) const SHOW_EDITOR_ACTION: &str = "show-saved-video";

pub(crate) const ABOUT: AboutDialogConfig = AboutDialogConfig {
    app_name: "Big Video Converter",
    app_icon: "big-video-converter",
    comments: "",
    credits: None,
};

/// The keys of the window.
pub(crate) const KEYS: [Key; 6] = [
    ("win.add-files", ("<Control>o", gettext_noop("Add Videos"))),
    (
        "win.add-folder",
        ("<Control><Shift>o", gettext_noop("Add a Folder")),
    ),
    ("win.convert", ("<Control>Return", gettext_noop("Convert"))),
    (
        "win.clear-queue",
        ("<Control>Delete", gettext_noop("Remove All from the List")),
    ),
    (
        "win.show-shortcuts",
        ("<Control>question", gettext_noop("Keyboard Shortcuts")),
    ),
    ("win.quit", ("<Control>q", gettext_noop("Quit"))),
];

thread_local! {
    static OPEN: OnlyWindow<Input> = const { OnlyWindow::new() };
}

/// Whether `program`, the first word of a command line, asks for the converter.
#[must_use]
pub fn is_named(program: &OsStr) -> bool {
    Path::new(program).file_name() == Some(OsStr::new(COMMAND))
}

/// Whether the converter's window is open, on screen or converting without it.
#[must_use]
pub fn is_open() -> bool {
    OPEN.with(|open| open.get().is_some())
}

/// Bring the window forward, made when there is none, and add `files`, folders
/// among them, to its list. `editor` changes the videos of the list.
pub fn open(app: &gtk::Application, editor: Editor, files: &[gio::File]) {
    let input = present(app, editor);
    if files.is_empty() {
        let _ = input.send(Input::Greet);
        return;
    }
    let paths: Vec<PathBuf> = files.iter().filter_map(FileExt::path).collect();
    // A window that is closing takes nothing more.
    let _ = input.send(Input::Open {
        has_remote: paths.len() < files.len(),
        paths,
    });
}

/// Bring the window forward, made when there is none, and add the video at
/// `path` to its list, changed as `edits` say. `editor` changes the videos of
/// the list.
pub fn open_edited(app: &gtk::Application, editor: Editor, path: PathBuf, edits: Edits) {
    // A window that is closing takes nothing more.
    let _ = present(app, editor).send(Input::OpenEdited(path, Box::new(edits)));
}

/// Open the video at `path` in `editor` at the second `position`, changed as
/// `edits` say. It joins the list, which stays off screen until the editor
/// closes; where it did so before, the person goes on with what they had.
pub fn edit(app: &gtk::Application, editor: Editor, path: PathBuf, edits: Edits, position: f64) {
    let (window, input) = only_window(app, editor);
    // One that never was on screen can then close like the others.
    WidgetExt::realize(&window);
    let _ = input.send(Input::Edit(path, Box::new(edits), position));
}

/// Offer in `editor` the edits kept to go on with, and begin another there. The
/// list stays off screen.
pub fn start(app: &gtk::Application, editor: Editor) {
    let (window, input) = only_window(app, editor);
    // One that never was on screen can then close like the others.
    WidgetExt::realize(&window);
    let _ = input.send(Input::Start);
}

fn present(app: &gtk::Application, editor: Editor) -> relm4::Sender<Input> {
    let (window, input) = only_window(app, editor);
    window.present();
    input
}

fn only_window(
    app: &gtk::Application,
    editor: Editor,
) -> (adw::ApplicationWindow, relm4::Sender<Input>) {
    OPEN.with(OnlyWindow::get)
        .unwrap_or_else(|| build_window(app, editor))
}

fn build_window(
    app: &gtk::Application,
    editor: Editor,
) -> (adw::ApplicationWindow, relm4::Sender<Input>) {
    if app.lookup_action(SHOW_ACTION).is_none() {
        register_resource_bytes(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/video-converter.gresource"
        )));
        let action = gio::ActionEntry::builder(SHOW_ACTION)
            .activate(move |app: &gtk::Application, _, _| open(app, editor, &[]))
            .build();
        let editor_action = gio::ActionEntry::builder(SHOW_EDITOR_ACTION)
            .activate(|_: &gtk::Application, _, _| {
                if let Some((_, input)) = OPEN.with(OnlyWindow::get) {
                    let _ = input.send(Input::Save(SaveAct::Show));
                }
            })
            .build();
        app.add_action_entries([action, editor_action]);
    }
    big_gtk_kit::css::install(
        include_str!("style.css"),
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    let content = Window::builder().launch(editor).detach();
    // The player's style sheet leaves out the windows of this class.
    let (window, input) = OPEN.with(|open| open.open(app, content, "big-video-converter", &KEYS));
    name_window(&window, APP_ID);
    (window, input)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use big_gtk_kit::widget_tree::descendants;
    use gtk::glib;

    use super::*;

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn closed_window_leaves_nothing() {
        gtk::init().expect("GTK");
        adw::init().expect("libadwaita");
        let app = adw::Application::builder()
            .application_id("br.com.biglinux.VideoConverterTest")
            .build();
        app.register(gio::Cancellable::NONE).expect("a session bus");
        let other = gtk::Window::builder().application(&app).build();

        let editor = Editor {
            edit: |_, _| {},
            start: |_, _| {},
            tell: |_| {},
        };
        open(app.upcast_ref(), editor, &[]);
        let window = OPEN.with(OnlyWindow::get).expect("an open window").0;
        open(app.upcast_ref(), editor, &[]);
        assert_eq!(app.windows().len(), 2, "one converter beside the other");
        let widgets: Vec<_> = std::iter::once(window.clone().upcast())
            .chain(descendants(&window))
            .map(|widget: gtk::Widget| (widget.type_(), widget.downgrade()))
            .collect();

        window.close();
        drop(window);
        let kept = || -> Vec<_> {
            let mut kept = widgets.clone();
            kept.retain(|(_, widget)| widget.upgrade().is_some());
            kept.into_iter().map(|(kind, _)| kind).collect()
        };
        let end = Instant::now() + Duration::from_secs(5);
        while !kept().is_empty() && Instant::now() < end {
            glib::MainContext::default().iteration(false);
        }
        assert!(kept().is_empty(), "still here: {:?}", kept());
        assert!(!is_open());
        assert_eq!(app.windows(), [other]);
    }
}
