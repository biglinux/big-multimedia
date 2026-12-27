//! Presets to choose from, and those a person adds.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use big_gtk_kit::dialog_page::BigDialogPage;
use big_gtk_kit::file_dialog::{FileRequest, local_path, present};
use big_gtk_kit::notice::{self, Kind};
use big_gtk_kit::timer::OnceTimer;
use big_gtk_kit::tooltip::icon_menu_button;
use big_media_app::desktop::open_file;
use big_media_components::player_chrome::spawn_blocking_result;
use big_media_convert::Preset;
use big_media_data::i18n::i18n;
use big_os_kit::file_io::create_dir_all;
use big_os_kit::storage::atomic_save_document;
use big_relm4_components::feedback::confirm::confirm_destructive;
use big_relm4_components::feedback::empty_state;
use big_relm4_components::layout::hamburger_menu::popover_menu;
use gtk::{gio, glib};

use crate::choices::{CODECS, Choices, TARGETS};
use crate::controls::{Change, Controls};
use crate::names;
use crate::pages::{assistant, say, told, trusted, window_of};
use crate::presets::{self, Found, Listed, has_words};
use crate::sidebar::Event;

/// A program that writes a file changes its folder several times at once.
const FOLDER_RESTS: Duration = Duration::from_millis(200);
/// What a card asks for inside, so that two stand side by side.
const CARD_WIDTH: i32 = 280;
const CARD_LETTERS: i32 = 32;
const NAME_LETTERS: i32 = 20;

/// What the cards and the menus act on. They own it, so it holds them weakly.
struct Page {
    grid: glib::WeakRef<gtk::FlowBox>,
    search: glib::WeakRef<gtk::SearchEntry>,
    /// Said while no card shows.
    nothing: glib::WeakRef<gtk::Label>,
    /// Holds what is told of files that are no preset.
    refused: glib::WeakRef<gtk::Box>,
    told: glib::WeakRef<gtk::Label>,
    /// The cards in their order.
    shown: RefCell<Vec<Rc<Listed>>>,
    used: RefCell<Option<Rc<Listed>>>,
    /// Tells of the folder once there is one.
    monitor: RefCell<Option<gio::FileMonitor>>,
    changed: OnceTimer,
    /// Counts the times the files were read, for the last alone is shown.
    reads: Cell<u32>,
    emit: Box<dyn Fn(Event)>,
}

pub fn fill(view: &BigDialogPage, controls: &mut Controls, emit: impl Fn(Event) + 'static) {
    let name = i18n("Search by name, tag or codec…");
    let search = gtk::SearchEntry::builder()
        .placeholder_text(&name)
        .search_delay(0)
        .build();
    search.update_property(&[gtk::accessible::Property::Label(&name)]);
    let grid = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .max_children_per_line(2)
        .row_spacing(12)
        .column_spacing(12)
        .valign(gtk::Align::Start)
        .css_classes(["presets"])
        .build();
    grid.update_property(&[gtk::accessible::Property::Label(&i18n("Presets"))]);
    let nothing = empty_state::line("");
    nothing.set_visible(false);
    let refused = gtk::Box::builder().visible(false).build();
    let told = told();
    let content = view.content();
    content.set_spacing(12);
    for part in [
        search.upcast_ref::<gtk::Widget>(),
        told.upcast_ref(),
        refused.upcast_ref(),
        grid.upcast_ref(),
        nothing.upcast_ref(),
    ] {
        content.append(part);
    }

    let page = Rc::new(Page {
        grid: grid.downgrade(),
        search: search.downgrade(),
        nothing: nothing.downgrade(),
        refused: refused.downgrade(),
        told: told.downgrade(),
        shown: RefCell::default(),
        used: RefCell::default(),
        monitor: RefCell::default(),
        changed: OnceTimer::new(),
        reads: Cell::default(),
        emit: Box::new(emit),
    });
    grid.set_filter_func({
        let page = Rc::downgrade(&page);
        move |card| page.upgrade().is_none_or(|page| page.is_found(card))
    });
    grid.connect_child_activated({
        let page = Rc::clone(&page);
        move |grid, card| {
            let preset = page.at(card);
            if let Some(preset) = preset {
                (page.emit)(Event::Preset(preset));
                close(grid);
            }
        }
    });
    search.connect_search_changed({
        let page = Rc::clone(&page);
        move |_| page.search()
    });
    // The field keeps Escape from the dialog.
    search.connect_stop_search(|search| {
        if search.text().is_empty() {
            close(search);
        } else {
            search.set_text("");
        }
    });
    controls.follow(&grid, {
        let page = Rc::downgrade(&page);
        move |_, choices: &Choices| {
            if let Some(page) = page.upgrade() {
                page.show_used(choices.preset.clone());
            }
        }
    });

    let create = gtk::Button::with_label(&i18n("Create with AI…"));
    create.connect_clicked({
        let page = Rc::clone(&page);
        move |create| {
            let page = Rc::clone(&page);
            assistant::open(create, move |preset| {
                (page.emit)(Event::Preset(Rc::new(preset)));
                if let Some(grid) = page.grid.upgrade() {
                    close(&grid);
                }
            });
        }
    });
    view.header().pack_start(&create);
    view.header().pack_end(&add_button(&page));
    page.read();
}

/// Close the dialog that holds `widget`.
fn close(widget: &impl IsA<gtk::Widget>) {
    let dialog = widget.ancestor(adw::Dialog::static_type());
    if let Some(dialog) = dialog.and_downcast::<adw::Dialog>() {
        dialog.close();
    }
}

/// A menu whose entries run what stands beside them.
fn menu(widget: &gtk::MenuButton, entries: Vec<(String, &'static str, Box<dyn Fn()>)>) {
    let actions = gio::SimpleActionGroup::new();
    let model = gio::Menu::new();
    for (label, name, run) in entries {
        let action = gio::SimpleAction::new(name, None);
        action.connect_activate(move |_, _| run());
        actions.add_action(&action);
        model.append(Some(&label), Some(&format!("preset.{name}")));
    }
    widget.insert_action_group("preset", Some(&actions));
    widget.set_popover(Some(&popover_menu(Some(model.upcast_ref()))));
}

fn add_button(page: &Rc<Page>) -> gtk::MenuButton {
    let button = icon_menu_button("list-add-symbolic", &i18n("Add a preset"), &[]);
    let run = |run: fn(&Rc<Page>)| -> Box<dyn Fn()> {
        let page = Rc::clone(page);
        Box::new(move || run(&page))
    };
    menu(
        &button,
        vec![
            (i18n("Import File…"), "import", run(Page::import)),
            (i18n("Paste From Clipboard"), "paste", run(Page::paste)),
            (
                i18n("Open Presets Folder"),
                "folder",
                run(Page::show_folder),
            ),
        ],
    );
    button
}

impl Page {
    fn at(&self, card: &gtk::FlowBoxChild) -> Option<Rc<Listed>> {
        let place = usize::try_from(card.index()).ok()?;
        self.shown.borrow().get(place).cloned()
    }

    fn typed(&self) -> glib::GString {
        let search = self.search.upgrade();
        search.map_or_default(|search| search.text())
    }

    fn is_found(&self, card: &gtk::FlowBoxChild) -> bool {
        self.at(card)
            .is_none_or(|preset| has_words(&preset.searched(), &self.typed()))
    }

    fn say(&self, text: &str) {
        say(&self.told, text);
    }

    fn window(&self) -> Option<gtk::Window> {
        self.grid.upgrade().as_ref().and_then(window_of)
    }

    /// Show the cards that have what is typed.
    fn search(&self) {
        let (Some(grid), Some(nothing)) = (self.grid.upgrade(), self.nothing.upgrade()) else {
            return;
        };
        grid.invalidate_filter();
        let typed = self.typed();
        let shown = self.shown.borrow();
        let is_any = shown
            .iter()
            .any(|preset| has_words(&preset.searched(), &typed));
        nothing.set_label(&i18n("No preset has “{text}”").replace("{text}", typed.trim()));
        nothing.set_visible(!is_any && !shown.is_empty());
    }

    /// Read the files again and show what they have.
    fn read(self: &Rc<Self>) {
        let read = self.reads.get().wrapping_add(1);
        self.reads.set(read);
        self.watch();
        let page = Rc::downgrade(self);
        spawn_blocking_result(
            || presets::list(&presets::folder()),
            move |found| {
                let page = page.upgrade();
                if let Some(page) = page.filter(|page| page.reads.get() == read) {
                    page.show(found);
                }
            },
        );
    }

    /// Read the files again when one changes, from when there is a folder.
    fn watch(self: &Rc<Self>) {
        let folder = presets::folder();
        if self.monitor.borrow().is_some() || !folder.is_dir() {
            return;
        }
        let folder = gio::File::for_path(folder);
        let monitor =
            folder.monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE);
        match monitor {
            Ok(monitor) => {
                let page = Rc::downgrade(self);
                monitor.connect_changed(move |_, _, _, _| {
                    let Some(this) = page.upgrade() else {
                        return;
                    };
                    let page = page.clone();
                    this.changed.arm(FOLDER_RESTS, move || {
                        if let Some(page) = page.upgrade() {
                            page.read();
                        }
                    });
                });
                self.monitor.replace(Some(monitor));
            }
            Err(error) => log::warn!("changes to presets go unnoticed: {error}"),
        }
    }

    fn show(self: &Rc<Self>, found: Found) {
        if let Some(refused) = self.refused.upgrade() {
            while let Some(old) = refused.first_child() {
                refused.remove(&old);
            }
            refused.set_visible(!found.refused.is_empty());
            if !found.refused.is_empty() {
                let of = |(file, problem): &(PathBuf, String)| {
                    let name = file.file_name().unwrap_or_default().to_string_lossy();
                    let told = format!("{name}: {problem}");
                    (name.into_owned(), told)
                };
                let (names, problems): (Vec<_>, Vec<_>) = found.refused.iter().map(of).unzip();
                let title = i18n("Ignored invalid preset file(s): {0}");
                let title = title.replace("{0}", &names.join(", "));
                let notice = notice::build(Kind::Warn, &title, Some(&problems.join("\n")), None);
                notice.set_hexpand(true);
                refused.append(&notice);
            }
        }
        let listed: Vec<_> = found.presets.into_iter().map(Rc::new).collect();
        let is_another = *self.shown.borrow() != listed;
        self.shown.replace(listed);
        if is_another {
            self.show_cards();
        }
        // The one in use changes with its file.
        let used = self.used.borrow().clone();
        let shown = self.shown.borrow();
        let now = used.and_then(|used| {
            let mut shown = shown.iter();
            shown
                .find(|now| now.id == used.id && **now != used)
                .cloned()
        });
        drop(shown);
        if let Some(now) = now {
            (self.emit)(Event::Preset(now));
        }
    }

    /// Mark the card of `used`.
    fn show_used(self: &Rc<Self>, used: Option<Rc<Listed>>) {
        let id = |preset: &Option<Rc<Listed>>| preset.as_ref().map(|preset| preset.id.clone());
        let is_another = id(&self.used.borrow()) != id(&used);
        self.used.replace(used);
        if is_another {
            self.show_cards();
        }
    }

    fn show_cards(self: &Rc<Self>) {
        let Some(grid) = self.grid.upgrade() else {
            return;
        };
        grid.remove_all();
        for preset in &*self.shown.borrow() {
            grid.append(&self.card(preset));
        }
        self.search();
    }

    fn card(self: &Rc<Self>, preset: &Rc<Listed>) -> gtk::FlowBoxChild {
        let used = self.used.borrow();
        let is_used = used.as_ref().is_some_and(|used| used.id == preset.id);
        let name = preset.name();
        let heading = text(&name, &["heading"]);
        heading.set_hexpand(true);
        heading.set_max_width_chars(NAME_LETTERS);
        let head = gtk::Box::builder().spacing(8).build();
        head.append(&heading);
        if is_used {
            let mark = gtk::Image::builder()
                .icon_name("object-select-symbolic")
                .css_classes(["accent"])
                .accessible_role(gtk::AccessibleRole::Presentation)
                .build();
            head.append(&mark);
        }
        head.append(&self.menu_of(preset, &name));

        let facts = adw::WrapBox::builder()
            .child_spacing(4)
            .line_spacing(4)
            .natural_line_length(CARD_WIDTH)
            .build();
        for fact in facts_of(preset) {
            let chip = gtk::Label::builder()
                .label(fact)
                .css_classes(["chip", "caption"])
                .build();
            facts.append(&chip);
        }
        let description = text(&preset.description(), &["dimmed"]);
        let words = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .css_classes(["card", "activatable"])
            .build();
        words.append(&head);
        words.append(&facts);
        words.append(&description);
        let card = gtk::FlowBoxChild::builder().child(&words).build();
        let named = if is_used {
            i18n("{name}, in use").replace("{name}", &name)
        } else {
            name
        };
        card.update_property(&[
            gtk::accessible::Property::Label(&named),
            gtk::accessible::Property::Description(&preset.description()),
        ]);
        card
    }

    fn menu_of(self: &Rc<Self>, preset: &Rc<Listed>, name: &str) -> gtk::MenuButton {
        let named = i18n("More actions for {name}").replace("{name}", name);
        let button = icon_menu_button("view-more-symbolic", &named, &["flat", "circular"]);
        button.set_valign(gtk::Align::Center);
        let run = |run: fn(&Rc<Self>, &Rc<Listed>)| -> Box<dyn Fn()> {
            let (page, preset) = (Rc::clone(self), Rc::clone(preset));
            Box::new(move || run(&page, &preset))
        };
        let mut entries = vec![
            (
                i18n("Duplicate for Editing"),
                "duplicate",
                run(Self::duplicate),
            ),
            (i18n("Export…"), "export", run(Self::export)),
        ];
        if let Some(file) = &preset.file {
            let file = file.clone();
            entries.push((
                i18n("Open in Text Editor"),
                "edit",
                Box::new(move || open_file(&file)),
            ));
            entries.push((i18n("Delete"), "delete", run(Self::ask_to_delete)));
        }
        menu(&button, entries);
        button
    }

    fn duplicate(self: &Rc<Self>, preset: &Rc<Listed>) {
        let (page, preset) = (Rc::clone(self), Rc::clone(preset));
        let listed = Listed::clone(&preset);
        spawn_blocking_result(
            move || presets::duplicate(&presets::folder(), &listed),
            move |copied| match copied {
                Ok(copy) => {
                    page.read();
                    let Some(file) = &copy.file else {
                        return;
                    };
                    let told = i18n("Saved as “{0}”. Edit it in {1}")
                        .replace("{1}", &file.display().to_string())
                        .replace("{0}", &copy.name());
                    page.say(&told);
                    open_file(file);
                }
                Err(problem) => page.say(&problem),
            },
        );
    }

    fn export(self: &Rc<Self>, preset: &Rc<Listed>) {
        let request = FileRequest::save_file(format!("{}.toml", preset.id))
            .titled(i18n("Export Preset"))
            .offering_suffixes(i18n("Preset files (*.toml)"), &["toml"]);
        let (page, preset) = (Rc::clone(self), Listed::clone(preset));
        present(self.window().as_ref(), request, move |answer| {
            let Some(path) = local_path(answer) else {
                return;
            };
            let shown = path.display().to_string();
            spawn_blocking_result(
                move || {
                    let text = preset.text()?;
                    atomic_save_document(&path, text.as_bytes()).map_err(|error| error.to_string())
                },
                move |saved| match saved {
                    Ok(()) => page.say(&i18n("Preset exported to {0}").replace("{0}", &shown)),
                    Err(problem) => page.say(&problem),
                },
            );
        });
    }

    fn ask_to_delete(self: &Rc<Self>, preset: &Rc<Listed>) {
        let Some(file) = preset.file.clone() else {
            return;
        };
        let (page, preset) = (Rc::clone(self), Rc::clone(preset));
        confirm_destructive(
            self.window().as_ref(),
            &i18n("Delete “{0}”?").replace("{0}", &preset.name()),
            &i18n("The preset file is removed: {0}").replace("{0}", &file.display().to_string()),
            &i18n("Delete"),
            &i18n("Cancel"),
            move |is_sure| {
                if !is_sure {
                    return;
                }
                if let Err(error) = std::fs::remove_file(&file) {
                    page.say(&error.to_string());
                    return;
                }
                let is_used = |used: &Rc<Listed>| used.id == preset.id;
                if page.used.borrow().as_ref().is_some_and(is_used) {
                    let released = Change::new(|choices| choices.preset = None);
                    (page.emit)(Event::Change(released));
                }
                page.read();
            },
        );
    }

    fn import(self: &Rc<Self>) {
        let request = FileRequest::open_file()
            .titled(i18n("Import Preset"))
            .offering_suffixes(i18n("Preset files (*.toml)"), &["toml"]);
        let page = Rc::clone(self);
        present(self.window().as_ref(), request, move |answer| {
            let Some(path) = local_path(answer) else {
                return;
            };
            spawn_blocking_result(
                move || presets::read(&path),
                move |text| match text {
                    Ok(text) => page.add(text),
                    Err(problem) => page.say(&problem),
                },
            );
        });
    }

    fn paste(self: &Rc<Self>) {
        let Some(grid) = self.grid.upgrade() else {
            return;
        };
        let page = Rc::clone(self);
        grid.clipboard()
            .read_text_async(gio::Cancellable::NONE, move |text| match text {
                Ok(text) => page.add(text.unwrap_or_default().into()),
                Err(error) => page.say(error.message()),
            });
    }

    /// Keep the preset in `text`, which someone else may have written.
    fn add(self: &Rc<Self>, text: String) {
        let page = Rc::clone(self);
        keep(self.window().as_ref(), text, move |kept| match kept {
            Ok(preset) => {
                page.say(&i18n("Preset “{0}” imported.").replace("{0}", &preset.name()));
                page.read();
            }
            Err(problem) => {
                let refused = i18n("The preset was not imported: {0}");
                page.say(&refused.replace("{0}", &problem));
            }
        });
    }

    fn show_folder(self: &Rc<Self>) {
        let folder = presets::folder();
        match create_dir_all(&folder) {
            Ok(()) => {
                self.watch();
                open_file(&folder);
            }
            Err(error) => self.say(&error.to_string()),
        }
    }
}

/// Keep the preset in `text` among the person's own, once they agree to what in
/// it reaches files. `done` gets it, or why it was refused.
pub fn keep(
    window: Option<&gtk::Window>,
    text: String,
    done: impl FnOnce(Result<Listed, String>) + 'static,
) {
    let reaching = match Preset::parse(&text) {
        Ok(preset) => preset.reaching_out(),
        Err(error) => return done(Err(error.to_string())),
    };
    let heading = i18n("This preset can read or write files");
    let body = i18n(
        "It contains FFmpeg settings that can open, create or overwrite files on this computer, or reach the network:\n\n{settings}\n\nImport it only if you trust where it came from.",
    );
    trusted(window, &heading, &body, &reaching, move || {
        spawn_blocking_result(move || presets::save(&presets::folder(), &text, None), done);
    });
}

fn text(text: &str, classes: &[&str]) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .max_width_chars(CARD_LETTERS)
        .xalign(0.0)
        .css_classes(classes)
        .build()
}

/// What tells `preset` from others.
fn facts_of(preset: &Listed) -> Vec<String> {
    let video = &preset.preset.video;
    let mut facts = Vec::new();
    if let Some(codec) = video.codec.as_deref() {
        let known = CODECS.iter().find(|(_, name)| *name == codec);
        facts.push(known.map_or_else(
            || i18n("Copy"),
            |(codec, _)| names::codec(*codec).to_owned(),
        ));
    }
    facts.extend(video.resolution.as_ref().map(|size| size.replace('x', "×")));
    facts.extend(preset.preset.format().map(str::to_uppercase));
    let target = |key| TARGETS.iter().find(|target| target.key == key);
    if let Some(target) = preset.preset.target().and_then(target) {
        let size = names::whole_size(target.bytes);
        facts.push(i18n("up to {size}").replace("{size}", &size));
    }
    facts.push(if preset.file.is_some() {
        i18n("Yours")
    } else {
        i18n("Bundled")
    });
    facts
}
