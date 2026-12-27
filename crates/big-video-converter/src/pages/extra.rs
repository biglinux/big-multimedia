//! What few people need: options for FFmpeg, and all the settings at once.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use big_gtk_kit::file_dialog::{FileRequest, local_path, present};
use big_gtk_kit::timer::OnceTimer;
use big_media_components::player_chrome::spawn_blocking_result;
use big_media_convert::FfmpegOptions;
use big_media_data::i18n::i18n;
use big_os_kit::file_io::read_bounded;
use big_os_kit::storage::atomic_save_document;
use big_relm4_components::feedback::announce::announce;
use big_relm4_components::feedback::confirm::confirm_destructive;
use big_relm4_components::feedback::field_error::FieldError;
use gtk::glib;

use crate::choices::Choices;
use crate::controls::{Change, Controls, column, explained, explained_wide, line};
use crate::exchange::{self, Imported};
use crate::sidebar::Event;

/// How long typing rests before what is wrong is said.
const TYPING_RESTS: Duration = Duration::from_millis(800);
const FILE_NAME: &str = "big-video-converter-settings.json";

pub fn fill(content: &gtk::Box, controls: &mut Controls, emit: impl Fn(Event) + Clone + 'static) {
    let title = i18n("Additional FFmpeg Options");
    let (entry, problem) = options(controls, &title, emit.clone());
    content.append(&explained_wide(
        "ffmpeg_flags",
        &title,
        &i18n(
            "For people who know FFmpeg: these win over the other options. Example: “-ss 60 -t 30” converts only 30 seconds, starting at 1 minute.",
        ),
        &column(&[entry.upcast_ref(), problem.line().upcast_ref()]),
    ));

    let told = gtk::Label::builder()
        .wrap(true)
        .xalign(0.0)
        .visible(false)
        .build();
    let export = gtk::Button::with_label(&i18n("Export…"));
    let import = gtk::Button::with_label(&i18n("Import…"));
    let shown = Rc::new(RefCell::new(Choices::default()));
    controls.follow(&export, {
        let shown = Rc::clone(&shown);
        move |_, choices| _ = shown.replace(choices.clone())
    });
    export.connect_clicked({
        let told = told.downgrade();
        move |export| ask_where_to_save(export, exchange::exported(&shown.borrow()), &told)
    });
    import.connect_clicked({
        let (told, emit) = (told.downgrade(), emit.clone());
        move |import| ask_what_to_read(import, &told, emit.clone())
    });
    let buttons = line(&[export.upcast_ref(), import.upcast_ref()]);
    buttons.set_homogeneous(true);
    content.append(&explained_wide(
        "settings_file",
        &i18n("Export or Import Settings"),
        &i18n("Save your conversion settings to a file, or load settings exported before."),
        &column(&[buttons.upcast_ref(), told.upcast_ref()]),
    ));

    let reset = gtk::Button::builder()
        .label(i18n("Reset…"))
        .valign(gtk::Align::Center)
        .css_classes(["destructive-action"])
        .build();
    reset.connect_clicked(move |_| emit(Event::Reset));
    content.append(&explained(
        "reset_settings",
        &i18n("Reset All Settings"),
        &i18n("Every option returns to its default. The list and your videos are kept."),
        &reset,
    ));
}

/// The field of the options, and the line that says why they cannot be used.
/// Only those that can are chosen.
fn options(
    controls: &mut Controls,
    title: &str,
    emit: impl Fn(Event) + 'static,
) -> (gtk::Entry, FieldError) {
    let entry = gtk::Entry::builder()
        .placeholder_text(i18n("e.g.: -ss 60 -t 30"))
        .css_classes(["monospace"])
        .build();
    entry.update_property(&[gtk::accessible::Property::Label(title)]);
    let problem = FieldError::under(&entry);
    // What is looked at once, however many changes a paste is.
    let next = OnceTimer::new();
    // As typed, or as they were shown.
    let known = Rc::new(RefCell::new(FfmpegOptions::default()));
    let looked: Rc<dyn Fn(&gtk::Entry)> = Rc::new({
        let (problem, known, next) = (problem.clone(), Rc::clone(&known), next.clone());
        move |entry| match FfmpegOptions::parse(&entry.text()) {
            Ok(options) => {
                problem.clear();
                known.replace(options.clone());
                let change = Change::new(move |choices| choices.options = options.clone());
                emit(Event::Change(change));
            }
            Err(error) => {
                let problem = problem.clone();
                next.arm(TYPING_RESTS, move || problem.show(&error.to_string()));
            }
        }
    });
    entry.connect_changed(move |entry| {
        let (entry, looked) = (entry.downgrade(), Rc::clone(&looked));
        next.arm(Duration::ZERO, move || {
            if let Some(entry) = entry.upgrade() {
                looked(&entry);
            }
        });
    });
    controls.follow(&entry, move |entry, choices| {
        // What is typed stays as it is, and so does what cannot be used.
        if known.replace(choices.options.clone()) != choices.options {
            entry.set_text(&choices.options.to_string());
        }
    });
    (entry, problem)
}

fn window_of(button: &gtk::Button) -> Option<gtk::Window> {
    button.root().and_downcast()
}

/// Said under the buttons that were pressed.
fn say(told: &glib::WeakRef<gtk::Label>, text: &str) {
    if let Some(told) = told.upgrade() {
        told.set_label(text);
        told.set_visible(true);
        announce(&told, text, gtk::AccessibleAnnouncementPriority::Medium);
    }
}

fn kind_of_file() -> String {
    i18n("Settings files (*.json)")
}

fn ask_where_to_save(export: &gtk::Button, file: String, told: &glib::WeakRef<gtk::Label>) {
    let request = FileRequest::save_file(FILE_NAME)
        .titled(i18n("Export Settings"))
        .offering_suffixes(kind_of_file(), &["json"]);
    let told = told.clone();
    present(window_of(export).as_ref(), request, move |answer| {
        let Some(path) = local_path(answer) else {
            return;
        };
        spawn_blocking_result(
            move || atomic_save_document(&path, file.as_bytes()).map_err(|error| error.to_string()),
            move |saved| match saved {
                Ok(()) => say(&told, &i18n("Settings exported")),
                Err(problem) => {
                    let failed = i18n("The settings could not be saved.");
                    say(&told, &format!("{failed} {problem}"));
                }
            },
        );
    });
}

fn ask_what_to_read(
    import: &gtk::Button,
    told: &glib::WeakRef<gtk::Label>,
    emit: impl Fn(Event) + 'static,
) {
    let request = FileRequest::open_file()
        .titled(i18n("Import Settings"))
        .offering_suffixes(kind_of_file(), &["json"]);
    let told = told.clone();
    let window = window_of(import);
    present(window.as_ref(), request, {
        let window = window.as_ref().map(ObjectExt::downgrade);
        move |answer| {
            let Some(path) = local_path(answer) else {
                return;
            };
            spawn_blocking_result(
                move || read(path),
                move |read| match read {
                    Ok(imported) => {
                        let window = window.and_then(|window| window.upgrade());
                        take(window.as_ref(), imported, told, emit);
                    }
                    Err(problem) => say(&told, &problem),
                },
            );
        }
    });
}

fn read(path: PathBuf) -> Result<Imported, String> {
    let file = read_bounded(&path, exchange::MOST_BYTES).map_err(|error| error.to_string())?;
    exchange::imported(&file)
}

/// Choose what `imported` says, once a person agrees to what in it reaches
/// files or the network.
fn take(
    window: Option<&gtk::Window>,
    imported: Imported,
    told: glib::WeakRef<gtk::Label>,
    emit: impl Fn(Event) + 'static,
) {
    let reaching = imported.reaching_out();
    let accept = move || {
        emit(Event::Change(Change::new(move |choices| {
            imported.apply(choices);
        })));
        say(&told, &i18n("Settings imported"));
    };
    if reaching.is_empty() {
        accept();
        return;
    }
    let body = i18n(
        "They have FFmpeg settings that can open, create or overwrite files on this computer, or reach the network:\n\n{settings}\n\nImport them only if you trust where they came from.",
    );
    confirm_destructive(
        window,
        &i18n("These settings can read or write files"),
        &body.replace("{settings}", &reaching.join("\n")),
        &i18n("Import Anyway"),
        &i18n("Cancel"),
        move |is_sure| {
            if is_sure {
                accept();
            }
        },
    );
}
