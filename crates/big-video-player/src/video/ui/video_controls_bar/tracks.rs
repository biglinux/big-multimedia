//! The menus of the subtitle and audio tracks, and opening a file with another
//! track.

use big_gtk_kit::file_dialog::{self, FileRequest};
use big_media_components::track_labels::{TrackFacts, TrackLabelText, name_tracks};

use super::*;

/// A track row of a menu: the id it selects and its check mark.
type TrackMark = (i64, gtk::Button, gtk::Image);

/// Both track menus are this wide, whatever their rows say.
const MENU_WIDTH: i32 = 300;
/// The style class of a row that opens a list one step in.
const NAV_ROW: &str = "menu-nav";
/// The style class of the row that goes back from such a list.
const BACK_ROW: &str = "menu-back";

impl VideoControlsBar {
    /// Build the Subtitles and Audio menus from mpv's track list: import a
    /// file, pick a track, or open the options dialog. The second subtitle
    /// has its own list, one step in. Check marks follow mpv each time a menu
    /// opens.
    pub(super) fn populate_track_menus(&self, tracks: &[TrackMetadata]) {
        let subtitles: Vec<&TrackMetadata> =
            tracks.iter().filter(|t| t.track_type == "sub").collect();
        let audio: Vec<&TrackMetadata> =
            tracks.iter().filter(|t| t.track_type == "audio").collect();
        self.populate_subtitle_menu(&subtitles);
        self.populate_audio_menu(&audio);
    }

    fn populate_subtitle_menu(&self, subtitles: &[&TrackMetadata]) {
        let popover = &self.subtitle_menu_popover;
        let labels = menu_labels(subtitles);
        let main = menu_list();
        main.append(&action_item(
            "document-open-symbolic",
            &i18n("Import Subtitle…"),
            popover,
            self.import_action(&self.subtitle_menu_button, TrackFile::Subtitle),
        ));
        main.append(&separator());
        main.append(&heading(&i18n("Subtitle")));
        let primary = track_items(
            &main,
            &pi18n("subtitle", "Off"),
            subtitles,
            &labels,
            popover,
            {
                let mpv = self.mpv.clone();
                move |id| {
                    if let Some(mpv) = mpv.borrow().as_ref() {
                        mpv.set_subtitle_track(id);
                    }
                }
            },
        );

        let stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::SlideLeftRight)
            .vhomogeneous(false)
            .interpolate_size(true)
            .build();
        let second_title = i18n("Second Subtitle");
        let second_value = gtk::Label::builder().css_classes(["dimmed"]).build();
        let second_row = nav_item(&second_title, &second_value);
        main.append(&separator());
        main.append(&second_row);
        main.append(&separator());
        main.append(&action_item(
            "preferences-other-symbolic",
            &i18n("Subtitle Options…"),
            popover,
            {
                let anchor = self.subtitle_menu_button.downgrade();
                move || activate(&anchor, "win.subtitle-options")
            },
        ));

        let (second, back, secondary) = self.second_subtitle_list(subtitles, &labels);
        stack.add_named(&main, Some("main"));
        stack.add_named(&second, Some("second"));
        second_row.connect_clicked({
            let (mpv, stack, secondary) = (self.mpv.clone(), stack.downgrade(), secondary.clone());
            move |_| {
                if let Some(stack) = stack.upgrade() {
                    stack.set_visible_child_name("second");
                }
                if let Some(mpv) = mpv.borrow().as_ref() {
                    // mpv shows a track once: the main one is no second choice.
                    let main = mpv.subtitle_track();
                    let already = i18n("Already the main subtitle");
                    for (id, row, _) in secondary.iter() {
                        let is_main = *id >= 0 && *id == main;
                        row.set_sensitive(!is_main);
                        row.set_tooltip_text(is_main.then_some(already.as_str()));
                    }
                    if let Some(row) = mark(&secondary, mpv.secondary_subtitle_track()) {
                        row.grab_focus();
                    }
                }
            }
        });
        back.connect_clicked({
            let (stack, second_row) = (stack.downgrade(), second_row.downgrade());
            move |_| {
                if let Some(stack) = stack.upgrade() {
                    stack.set_visible_child_name("main");
                }
                if let Some(row) = second_row.upgrade() {
                    row.grab_focus();
                }
            }
        });

        let mpv = self.mpv.clone();
        let names: Vec<(i64, String)> = std::iter::once((-1, pi18n("subtitle", "Off")))
            .chain(
                subtitles
                    .iter()
                    .zip(&labels)
                    .map(|(track, (name, _))| (track.id, name.clone())),
            )
            .collect();
        let second_row = second_row.downgrade();
        let second_value = second_value.downgrade();
        let shown = stack.downgrade();
        set_menu(popover, &stack, move || {
            let mpv = mpv.borrow().clone()?;
            let second_id = mpv.secondary_subtitle_track().max(-1);
            mark(&secondary, second_id);
            if let (Some(row), Some(label)) = (second_row.upgrade(), second_value.upgrade())
                && let Some((_, name)) = names.iter().find(|(id, _)| *id == second_id)
            {
                label.set_label(name);
                row.update_property(&[gtk::accessible::Property::Label(&format!(
                    "{second_title}, {name}"
                ))]);
            }
            if let Some(stack) = shown.upgrade() {
                stack.set_visible_child_full("main", gtk::StackTransitionType::None);
            }
            mark(&primary, mpv.subtitle_track())
        });
    }

    /// The second subtitle's own list, one step into the Subtitles menu, and
    /// its heading row, which goes back.
    fn second_subtitle_list(
        &self,
        subtitles: &[&TrackMetadata],
        labels: &[(String, String)],
    ) -> (gtk::Box, gtk::Button, Rc<[TrackMark]>) {
        let list = menu_list();
        let back = back_item(&i18n("Second Subtitle"));
        list.append(&back);
        let mpv = self.mpv.clone();
        let marks = track_items(
            &list,
            &pi18n("subtitle", "Off"),
            subtitles,
            labels,
            &self.subtitle_menu_popover,
            move |id| {
                if let Some(mpv) = mpv.borrow().as_ref() {
                    if id < 0 {
                        mpv.disable_secondary_sub();
                    } else {
                        mpv.set_secondary_sid(id);
                    }
                }
            },
        );
        (list, back, marks)
    }

    fn populate_audio_menu(&self, audio: &[&TrackMetadata]) {
        let popover = &self.audio_track_menu_popover;
        let list = menu_list();
        list.append(&action_item(
            "document-open-symbolic",
            &i18n("Import Audio…"),
            popover,
            self.import_action(&self.audio_track_menu_button, TrackFile::Audio),
        ));
        list.append(&separator());
        list.append(&heading(&i18n("Audio Track")));
        let tracks = track_items(&list, &i18n("Off"), audio, &menu_labels(audio), popover, {
            let mpv = self.mpv.clone();
            move |id| {
                if let Some(mpv) = mpv.borrow().as_ref() {
                    mpv.set_audio_track(id);
                }
            }
        });
        list.append(&separator());
        list.append(&action_item(
            "preferences-other-symbolic",
            &i18n("Equalizer and Sync…"),
            popover,
            {
                let anchor = self.audio_track_menu_button.downgrade();
                move || activate(&anchor, "win.audio-options")
            },
        ));
        let mpv = self.mpv.clone();
        set_menu(popover, &list, move || {
            mark(&tracks, mpv.borrow().as_ref()?.audio_track())
        });
    }

    /// The Import row's action: pick a `kind` file, starting in the playing
    /// video's folder.
    fn import_action(&self, anchor: &gtk::Button, kind: TrackFile) -> impl Fn() + 'static {
        let (mpv, current_file, anchor) = (
            self.mpv.clone(),
            self.current_file.clone(),
            anchor.downgrade(),
        );
        move || {
            let folder = current_file.borrow().as_deref().and_then(|file| {
                big_media_engines::url::media_path(file)
                    .parent()
                    .map(std::path::Path::to_path_buf)
            });
            if let Some(anchor) = anchor.upgrade() {
                open_track_file_dialog(&mpv, &anchor, kind, folder);
            }
        }
    }
}

/// Show `content` in `popover`, calling `on_open` now and each time it opens.
/// Opened, the menu takes the keyboard on the row `on_open` returns, so the
/// arrows move in it instead of acting on the player. The handler is the
/// content's, so a menu built again drops the old one.
fn set_menu(
    popover: &gtk::Popover,
    content: &impl IsA<gtk::Widget>,
    on_open: impl Fn() -> Option<gtk::Button> + 'static,
) {
    popover.add_css_class("menu");
    popover.add_css_class("track-menu");
    popover.set_width_request(MENU_WIDTH);
    // The menu is not modal: every key that moves the focus stays in it, or
    // at its first or last row the focus would go on to the bar.
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(|keys, key, _, modifiers| {
        use gtk::gdk::Key;
        let Some(content) = keys.widget() else {
            return glib::Propagation::Proceed;
        };
        match key {
            Key::Up | Key::KP_Up => {
                content.child_focus(gtk::DirectionType::Up);
            }
            Key::Down | Key::KP_Down => {
                content.child_focus(gtk::DirectionType::Down);
            }
            Key::Tab | Key::ISO_Left_Tab => {
                let backward = key == Key::ISO_Left_Tab
                    || modifiers.contains(gtk::gdk::ModifierType::SHIFT_MASK);
                let direction = if backward {
                    gtk::DirectionType::TabBackward
                } else {
                    gtk::DirectionType::TabForward
                };
                content.child_focus(direction);
            }
            // Right opens the list a row leads to, Left goes back from one.
            Key::Right | Key::KP_Right => {
                if let Some(row) = focused_row(&content)
                    && row.has_css_class(NAV_ROW)
                {
                    row.activate();
                }
            }
            Key::Left | Key::KP_Left => {
                if let Some(back) = big_gtk_kit::widget_tree::descendants(&content)
                    .find(|widget| widget.has_css_class(BACK_ROW) && widget.is_drawable())
                {
                    back.activate();
                }
            }
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    });
    content.add_controller(keys);
    // A film can have more tracks than the window has room for.
    let scroller = popover
        .child()
        .and_downcast::<gtk::ScrolledWindow>()
        .unwrap_or_else(|| {
            let scroller = gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .propagate_natural_height(true)
                .build();
            popover.set_child(Some(&scroller));
            popover.connect_show({
                let scroller = scroller.downgrade();
                move |popover| {
                    let window = popover.parent().and_then(|anchor| anchor.root());
                    if let (Some(window), Some(scroller)) = (window, scroller.upgrade()) {
                        scroller.set_max_content_height(menu_height(window.height()));
                    }
                }
            });
            scroller
        });
    scroller.set_child(Some(content));
    on_open();
    content.connect_map(move |_| {
        if let Some(row) = on_open() {
            row.grab_focus();
        }
    });
}

/// The most a menu over the controls takes of a window `window` pixels tall:
/// what is left above them, and a few rows in the shortest one.
fn menu_height(window: i32) -> i32 {
    (window - 160).max(200)
}

/// The row of `content` holding the keyboard focus.
fn focused_row(content: &gtk::Widget) -> Option<gtk::Widget> {
    let mut focused = content.focus_child()?;
    while let Some(child) = focused.focus_child() {
        focused = child;
    }
    Some(focused)
}

/// Activate `action` from where the bar's actions resolve.
fn activate(anchor: &glib::WeakRef<gtk::Button>, action: &str) {
    if let Some(anchor) = anchor.upgrade() {
        let _ = anchor.activate_action(action, None);
    }
}

fn menu_list() -> gtk::Box {
    gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(6)
        .margin_end(6)
        .build()
}

fn separator() -> gtk::Separator {
    gtk::Separator::builder()
        .orientation(gtk::Orientation::Horizontal)
        .margin_top(6)
        .margin_bottom(6)
        .build()
}

/// A dim section heading inside a menu.
fn heading(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .margin_start(12)
        .margin_top(4)
        .margin_bottom(4)
        .css_classes(["caption-heading", "dimmed"])
        .build()
}

fn menu_button(content: &gtk::Box, role: gtk::AccessibleRole, name: &str) -> gtk::Button {
    let button = gtk::Button::builder()
        .child(content)
        .css_classes(["flat", "menu-row"])
        .accessible_role(role)
        .build();
    button.update_property(&[gtk::accessible::Property::Label(name)]);
    button
}

fn row_box() -> gtk::Box {
    gtk::Box::builder().spacing(12).build()
}

fn row_label(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(32)
        .css_classes(["body"])
        .build()
}

/// A row that closes the menu, then does something.
fn action_item(
    icon: &str,
    label: &str,
    popover: &gtk::Popover,
    on_click: impl Fn() + 'static,
) -> gtk::Button {
    let content = row_box();
    content.append(&gtk::Image::from_icon_name(icon));
    content.append(&row_label(label));
    let button = menu_button(&content, gtk::AccessibleRole::MenuItem, label);
    let popover = popover.downgrade();
    button.connect_clicked(move |_| {
        if let Some(popover) = popover.upgrade() {
            popover.popdown();
        }
        on_click();
    });
    button
}

/// A row that opens a list one step in, saying what is chosen there.
fn nav_item(label: &str, value: &gtk::Label) -> gtk::Button {
    let content = row_box();
    // Keeps the label in line with the track names under their check marks.
    content.append(&gtk::Image::builder().pixel_size(16).build());
    content.append(&row_label(label));
    content.append(value);
    content.append(&gtk::Image::from_icon_name("go-next-symbolic"));
    let button = menu_button(&content, gtk::AccessibleRole::MenuItem, label);
    button.update_property(&[gtk::accessible::Property::HasPopup(true)]);
    button.add_css_class(NAV_ROW);
    button
}

/// The heading row of a list one step in, which goes back.
fn back_item(label: &str) -> gtk::Button {
    let content = row_box();
    content.append(&gtk::Image::from_icon_name("go-previous-symbolic"));
    content.append(
        &gtk::Label::builder()
            .label(label)
            .xalign(0.0)
            .hexpand(true)
            .css_classes(["heading"])
            .build(),
    );
    let button = menu_button(&content, gtk::AccessibleRole::MenuItem, &i18n("Back"));
    button.add_css_class(BACK_ROW);
    button
}

/// "Off" and one row per track, named by `labels`, each choosing its id (-1
/// for off) and closing the menu.
fn track_items(
    list: &gtk::Box,
    off: &str,
    tracks: &[&TrackMetadata],
    labels: &[(String, String)],
    popover: &gtk::Popover,
    choose: impl Fn(i64) + Clone + 'static,
) -> Rc<[TrackMark]> {
    let rows = std::iter::once((-1, (off.to_owned(), String::new()))).chain(
        tracks
            .iter()
            .zip(labels)
            .map(|(track, label)| (track.id, label.clone())),
    );
    let mut marks = Vec::new();
    for (id, (name, detail)) in rows {
        let check = gtk::Image::from_icon_name("object-select-symbolic");
        let content = row_box();
        content.append(&check);
        content.append(&row_label(&name));
        if !detail.is_empty() {
            content.append(
                &gtk::Label::builder()
                    .label(&detail)
                    .css_classes(["caption", "dimmed"])
                    .build(),
            );
        }
        let accessible_name = if detail.is_empty() {
            name
        } else {
            format!("{name}, {detail}")
        };
        let button = menu_button(
            &content,
            gtk::AccessibleRole::MenuItemRadio,
            &accessible_name,
        );
        let popover = popover.downgrade();
        let choose = choose.clone();
        button.connect_clicked(move |_| {
            choose(id);
            if let Some(popover) = popover.upgrade() {
                popover.popdown();
            }
        });
        list.append(&button);
        marks.push((id, button, check));
    }
    Rc::from(marks)
}

/// Check the row of `chosen` and clear the rest; the marks keep their room.
/// Returns the checked row.
fn mark(marks: &[TrackMark], chosen: i64) -> Option<gtk::Button> {
    let chosen = chosen.max(-1);
    let mut checked = None;
    for (id, button, check) in marks {
        let on = *id == chosen;
        if on {
            checked = Some(button.clone());
        }
        check.set_opacity(if on { 1.0 } else { 0.0 });
        button.update_state(&[gtk::accessible::State::Checked(if on {
            gtk::AccessibleTristate::True
        } else {
            gtk::AccessibleTristate::False
        })]);
    }
    checked
}

/// Each track's name and detail, its language in the person's language.
fn menu_labels(tracks: &[&TrackMetadata]) -> Vec<(String, String)> {
    let languages: Vec<Option<String>> = tracks
        .iter()
        .map(|track| big_media_data::i18n::language_name(&track.lang))
        .collect();
    let facts: Vec<TrackFacts<'_>> = tracks
        .iter()
        .zip(&languages)
        .map(|(track, language)| TrackFacts {
            id: track.id,
            title: &track.title,
            language: language.as_deref(),
            codec: &track.codec,
            imported: track.external,
        })
        .collect();
    name_tracks(
        &facts,
        TrackLabelText {
            track: &i18n("Track"),
            imported: &pi18n("media track", "Imported"),
        },
    )
}

#[derive(Clone, Copy)]
enum TrackFile {
    Subtitle,
    Audio,
}

/// Pick a subtitle or sound file, starting in `folder`, and add it to the
/// playing video as a new track, shown or heard at once. A file mpv cannot
/// read as one is said in the notice row.
fn open_track_file_dialog(
    mpv: &MpvSlot,
    anchor: &gtk::Button,
    kind: TrackFile,
    folder: Option<std::path::PathBuf>,
) {
    let window = anchor.root().and_downcast::<gtk::Window>();
    let mut request = match kind {
        TrackFile::Subtitle => FileRequest::open_file()
            .titled(i18n("Import Subtitle"))
            .offering_suffixes(
                i18n("Subtitle files"),
                big_media_engines::media_files::SUBTITLE_EXTENSIONS,
            ),
        TrackFile::Audio => FileRequest::open_file()
            .titled(i18n("Import Audio"))
            .offering_suffixes(
                i18n("Audio Files"),
                big_media_engines::media_files::AUDIO_EXTENSIONS,
            ),
    };
    if let Some(folder) = folder {
        request = request.starting_in(folder);
    }
    let mpv = mpv.clone();
    file_dialog::present(window.as_ref(), request, move |answer| {
        let Some(path) = file_dialog::local_path(answer) else {
            return;
        };
        let Some(mpv) = mpv.borrow().clone() else {
            return;
        };
        let name = big_media_app::files::file_name(&path);
        let path = big_media_engines::url::path_text(&path);
        let added = match kind {
            TrackFile::Subtitle => mpv.add_subtitle_file(&path),
            TrackFile::Audio => mpv.add_audio_file(&path),
        };
        if !added {
            let refusal = match kind {
                TrackFile::Subtitle => {
                    i18n("Could not read “{file}” as a subtitle: choose another file.")
                }
                TrackFile::Audio => {
                    i18n("Could not read “{file}” as a sound track: choose another file.")
                }
            }
            .replace("{file}", &name);
            crate::video::ui::video_shell::send_to_shell(
                crate::video::ui::video_shell::VideoShellInput::Notify(refusal),
            );
        }
    });
}
