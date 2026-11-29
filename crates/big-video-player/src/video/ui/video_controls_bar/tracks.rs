use super::*;
use big_gtk_kit::file_dialog::{self, FileRequest};
use big_media_components::track_labels::{TrackLabelText, track_label};

/// A track row of a menu: the id it selects and its check mark.
type TrackMark = (i64, gtk::Button, gtk::Image);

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
        let main = menu_list();
        main.append(&action_item(
            "document-open-symbolic",
            &i18n("Import Subtitle…"),
            popover,
            {
                let mpv = self.mpv.clone();
                let anchor = self.subtitle_menu_button.clone();
                move || open_track_file_dialog(&mpv, &anchor, TrackFile::Subtitle)
            },
        ));
        main.append(&separator());
        main.append(&heading(&i18n("Subtitle")));
        let primary = track_items(&main, &i18n("Off"), subtitles, popover, {
            let mpv = self.mpv.clone();
            move |id| {
                if let Some(mpv) = mpv.borrow().as_ref() {
                    mpv.set_subtitle_track(id);
                }
            }
        });

        let stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::SlideLeftRight)
            .vhomogeneous(false)
            .interpolate_size(true)
            .build();
        let second_value = gtk::Label::builder().css_classes(["dimmed"]).build();
        main.append(&separator());
        main.append(&nav_item(
            &i18n("Second Subtitle"),
            &second_value,
            show_page(&stack, "second"),
        ));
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

        let (second, secondary) = self.second_subtitle_list(&stack, subtitles);
        stack.add_named(&main, Some("main"));
        stack.add_named(&second, Some("second"));

        let mpv = self.mpv.clone();
        let names: Vec<(i64, String)> = std::iter::once((-1, i18n("Off")))
            .chain(
                subtitles
                    .iter()
                    .map(|track| (track.id, track_name(track).0)),
            )
            .collect();
        let second_value = second_value.downgrade();
        let shown = stack.downgrade();
        set_menu(popover, &stack, move || {
            let Some(mpv) = mpv.borrow().clone() else {
                return;
            };
            let second_id = mpv.secondary_subtitle_track().max(-1);
            mark(&primary, mpv.subtitle_track());
            mark(&secondary, second_id);
            if let Some(label) = second_value.upgrade()
                && let Some((_, name)) = names.iter().find(|(id, _)| *id == second_id)
            {
                label.set_label(name);
            }
            if let Some(stack) = shown.upgrade() {
                stack.set_visible_child_full("main", gtk::StackTransitionType::None);
            }
        });
    }

    /// The second subtitle's own list, one step into the Subtitles menu.
    fn second_subtitle_list(
        &self,
        stack: &gtk::Stack,
        subtitles: &[&TrackMetadata],
    ) -> (gtk::Box, Rc<[TrackMark]>) {
        let list = menu_list();
        list.append(&back_item(
            &i18n("Second Subtitle"),
            show_page(stack, "main"),
        ));
        let mpv = self.mpv.clone();
        let marks = track_items(
            &list,
            &i18n("Off"),
            subtitles,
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
        (list, marks)
    }

    fn populate_audio_menu(&self, audio: &[&TrackMetadata]) {
        let popover = &self.audio_track_menu_popover;
        let list = menu_list();
        list.append(&action_item(
            "document-open-symbolic",
            &i18n("Import Audio…"),
            popover,
            {
                let mpv = self.mpv.clone();
                let anchor = self.audio_track_menu_button.clone();
                move || open_track_file_dialog(&mpv, &anchor, TrackFile::Audio)
            },
        ));
        list.append(&separator());
        list.append(&heading(&i18n("Audio Track")));
        let tracks = track_items(&list, &i18n("Off"), audio, popover, {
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
            &i18n("Audio Options…"),
            popover,
            {
                let anchor = self.audio_track_menu_button.downgrade();
                move || activate(&anchor, "win.audio-options")
            },
        ));
        let mpv = self.mpv.clone();
        set_menu(popover, &list, move || {
            if let Some(mpv) = mpv.borrow().as_ref() {
                mark(&tracks, mpv.audio_track());
            }
        });
    }
}

/// Show `content` in `popover`, calling `on_open` now and each time it opens.
/// The handler is the content's, so a menu built again drops the old one.
fn set_menu(popover: &gtk::Popover, content: &impl IsA<gtk::Widget>, on_open: impl Fn() + 'static) {
    popover.add_css_class("menu");
    popover.add_css_class("track-menu");
    popover.set_child(Some(content));
    on_open();
    content.connect_map(move |_| on_open());
}

/// Slide `stack` to its page `name`.
fn show_page(stack: &gtk::Stack, name: &'static str) -> impl Fn() + 'static {
    let stack = stack.downgrade();
    move || {
        if let Some(stack) = stack.upgrade() {
            stack.set_visible_child_name(name);
        }
    }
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
fn nav_item(label: &str, value: &gtk::Label, on_click: impl Fn() + 'static) -> gtk::Button {
    let content = row_box();
    // Keeps the label in line with the track names under their check marks.
    content.append(&gtk::Image::builder().pixel_size(16).build());
    content.append(&row_label(label));
    content.append(value);
    content.append(&gtk::Image::from_icon_name("go-next-symbolic"));
    let button = menu_button(&content, gtk::AccessibleRole::MenuItem, label);
    button.update_property(&[gtk::accessible::Property::HasPopup(true)]);
    button.connect_clicked(move |_| on_click());
    button
}

/// The heading row of a list one step in, which goes back.
fn back_item(label: &str, on_click: impl Fn() + 'static) -> gtk::Button {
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
    button.connect_clicked(move |_| on_click());
    button
}

/// "Off" and one row per track, each choosing its id (-1 for off) and
/// closing the menu.
fn track_items(
    list: &gtk::Box,
    off: &str,
    tracks: &[&TrackMetadata],
    popover: &gtk::Popover,
    choose: impl Fn(i64) + Clone + 'static,
) -> Rc<[TrackMark]> {
    let rows = std::iter::once((-1, (off.to_owned(), String::new())))
        .chain(tracks.iter().map(|track| (track.id, track_name(track))));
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
            name.clone()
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
fn mark(marks: &[TrackMark], chosen: i64) {
    let chosen = chosen.max(-1);
    for (id, button, check) in marks {
        let on = *id == chosen;
        check.set_opacity(if on { 1.0 } else { 0.0 });
        button.update_state(&[gtk::accessible::State::Checked(if on {
            gtk::AccessibleTristate::True
        } else {
            gtk::AccessibleTristate::False
        })]);
    }
}

/// A track's name and detail, its language in the person's language.
fn track_name(track: &TrackMetadata) -> (String, String) {
    let language = big_media_data::i18n::language_name(&track.lang);
    track_label(
        track.id,
        &track.title,
        language.as_deref(),
        &track.codec,
        track.external,
        TrackLabelText {
            track: &i18n("Track"),
            imported: &crate::i18n::pi18n("media track", "Imported"),
        },
    )
}

#[derive(Clone, Copy)]
enum TrackFile {
    Subtitle,
    Audio,
}

/// Pick a subtitle or sound file and add it to the playing video as a new
/// track, shown or heard at once.
fn open_track_file_dialog(mpv: &MpvSlot, anchor: &gtk::Button, kind: TrackFile) {
    let window = anchor.root().and_downcast::<gtk::Window>();
    let request = match kind {
        TrackFile::Subtitle => FileRequest::open_file()
            .titled(i18n("Import Subtitle"))
            .offering_suffixes(
                i18n("Subtitle files"),
                big_media_components::media::files::SUBTITLE_EXTENSIONS,
            ),
        TrackFile::Audio => FileRequest::open_file()
            .titled(i18n("Import Audio"))
            .offering_suffixes(
                i18n("Audio Files"),
                big_media_components::media::files::AUDIO_EXTENSIONS,
            ),
    };
    let mpv = mpv.clone();
    file_dialog::present(window.as_ref(), request, move |answer| {
        let Some(path) = file_dialog::local_path(answer) else {
            return;
        };
        if let Some(mpv) = mpv.borrow().as_ref() {
            let path = path.to_string_lossy();
            match kind {
                TrackFile::Subtitle => mpv.add_subtitle_file(&path),
                TrackFile::Audio => mpv.add_audio_file(&path),
            }
        }
    });
}
