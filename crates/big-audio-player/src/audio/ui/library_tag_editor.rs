//! Multi-field tag-editor dialog for the `LibraryPanel` (push-model).
//!
//! A two-pane
//! `adw::NavigationSplitView`: the sidebar shows the album art + read-only file
//! info (path/format/bitrate/sample-rate/channels/size); the content pane shows
//! the editable metadata group (title/artist/album/album_artist/genre/year/
//! track#/disc#/comment) plus an optional MusicBrainz lookup button.
//!
//! Push model: the dialog never touches the DB, mpv, or network. Save emits
//! [`LibraryPanelOutput::WriteTags`](crate::audio::ui::library_panel::LibraryPanelOutput::WriteTags); the shell does the off-thread file write +
//! DB row update + queue/view refresh. The MusicBrainz button emits
//! [`LibraryPanelOutput::MusicBrainzLookup`](crate::audio::ui::library_panel::LibraryPanelOutput::MusicBrainzLookup); the shell does the blocking lookup
//! and pushes the result back through [`LibraryPanelInput::MusicBrainzLookupResolved`](crate::audio::ui::library_panel::LibraryPanelInput::MusicBrainzLookupResolved).
//! The art read still runs off-thread.

mod spec;
#[cfg(test)]
mod tests;

use std::cell::OnceCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use relm4::ComponentSender;

use big_media_components::player_chrome::spawn_blocking_result;
use big_media_widgets::layout::dialog_footer::{BigDialogFooter, BigDialogFooterSpec};
use big_relm4_components::layout::{
    dialog_page::BigDialogPage, preferences::BigPreferencesGroupSpec,
};

use crate::db::models::Track;
use crate::i18n::i18n;
use crate::library::tags::TagField;

use super::library_panel::{LibraryPanel, LibraryPanelOutput};
use spec::{
    changed_fields, musicbrainz_fill_plan, read_only_metadata_rows,
    should_apply_musicbrainz_result, should_offer_musicbrainz_lookup,
};

/// Weak handle used by the panel to push async MusicBrainz results into the
/// currently open editor dialog.
#[derive(Clone)]
pub(super) struct TagEditorHandle {
    track_id: i64,
    lookup_button: glib::WeakRef<gtk::Button>,
    genre_row: glib::WeakRef<adw::EntryRow>,
    year_row: glib::WeakRef<adw::EntryRow>,
    track_row: glib::WeakRef<adw::EntryRow>,
}

impl TagEditorHandle {
    pub(super) fn track_id(&self) -> i64 {
        self.track_id
    }

    pub(super) fn apply_musicbrainz_result(
        &self,
        found: big_media_runtime::Result<Option<crate::library::musicbrainz::MbMetadata>>,
    ) -> bool {
        let lookup_button = self.lookup_button.upgrade();
        let genre_row = self.genre_row.upgrade();
        let year_row = self.year_row.upgrade();
        let track_row = self.track_row.upgrade();
        if !should_apply_musicbrainz_result(
            lookup_button.is_some(),
            genre_row.is_some(),
            year_row.is_some(),
            track_row.is_some(),
        ) {
            return false;
        }
        let (Some(button), Some(genre_row), Some(year_row), Some(track_row)) =
            (lookup_button, genre_row, year_row, track_row)
        else {
            return false;
        };
        apply_musicbrainz_result(&button, &genre_row, &year_row, &track_row, found);
        true
    }
}

/// Build + present the tag-editor dialog for `track`. Save emits `WriteTags`;
/// MusicBrainz lookup emits `MusicBrainzLookup` and returns a result handle.
pub(super) fn show_tag_editor(
    parent: Option<&gtk::Window>,
    track: &Track,
    sender: &ComponentSender<LibraryPanel>,
) -> Option<TagEditorHandle> {
    const CONTENT_W: i32 = 900;
    const CONTENT_H: i32 = 640;

    let dialog = big_gtk_kit::dialog::Dialog::builder(parent)
        .title(i18n("Track Info"))
        .content_width(CONTENT_W)
        .content_height(CONTENT_H)
        .build();

    let page = BigDialogPage::plain();
    let footer = BigDialogFooter::new(&BigDialogFooterSpec::new(i18n("Cancel"), i18n("Save")));
    let save_button = footer.accept_button().clone();
    save_button.set_sensitive(false);

    let split = adw::NavigationSplitView::new();
    split.set_hexpand(true);
    split.set_vexpand(true);
    split.set_min_sidebar_width(340.0);
    split.set_max_sidebar_width(420.0);
    split.set_sidebar(Some(&build_sidebar_page(track)));

    let rows = EditRows::new();
    let (content_page, editor_handle) = build_content_page(track, &rows, &save_button, sender);
    split.set_content(Some(&content_page));
    page.content().append(&split);
    page.root().add_bottom_bar(footer.root());
    let banner = big_media_widgets::layout::media_window::plain_banner();
    page.root().add_top_bar(&banner);
    dialog.set_child(Some(&page.into_root()));

    footer.close_on_cancel(&dialog);
    wire_save(&dialog, &save_button, &banner, track, &rows, sender);

    // The rows cannot take the focus before the file is read, and the file's
    // path would, scrolling the cover out of view.
    dialog.set_focus(Some(footer.cancel_button()));
    dialog.present();
    editor_handle
}

/// One row per [`TagField`], and what the file held when it was read.
#[derive(Clone)]
struct EditRows {
    rows: [adw::EntryRow; 9],
    in_file: Rc<OnceCell<[String; 9]>>,
}

impl EditRows {
    fn new() -> Self {
        Self {
            rows: TagField::ALL.map(|field| {
                big_relm4_components::input::entry_row::build(
                    adw::EntryRow::builder().title(field_title(field)),
                )
            }),
            in_file: Rc::default(),
        }
    }

    fn row(&self, field: TagField) -> &adw::EntryRow {
        &self.rows[field as usize]
    }

    fn set_editable(&self, editable: bool) {
        for row in &self.rows {
            row.set_editable(editable);
        }
    }

    /// The fields that differ from the file, or `None` while it was not read
    /// or when a changed text cannot be written.
    fn changes(&self) -> Option<Vec<(TagField, String)>> {
        let texts = self.rows.each_ref().map(EditableExt::text);
        let changes = changed_fields(
            self.in_file.get()?,
            texts.each_ref().map(glib::GString::as_str),
        );
        let valid = changes.iter().all(|(field, text)| field.accepts(text));
        valid.then_some(changes)
    }

    /// Mark the changed rows whose text cannot be written, and say why.
    fn mark_refused(&self) {
        let Some(in_file) = self.in_file.get() else {
            return;
        };
        for (field, row) in TagField::ALL.into_iter().zip(&self.rows) {
            let text = row.text();
            let refused = text != in_file[field as usize] && !field.accepts(text.trim());
            let hint = match field {
                TagField::Date => i18n("Type a year, such as 1975, or a date, such as 1975-10-31"),
                _ => i18n("Type a number, such as 3, or 3/12"),
            };
            // In the title, where touch and a screen reader find it too.
            row.set_title(&if refused { hint } else { field_title(field) });
            if refused {
                row.add_css_class("error");
                row.update_state(&[gtk::accessible::State::Invalid(
                    gtk::AccessibleInvalidState::True,
                )]);
            } else {
                row.remove_css_class("error");
                row.reset_state(gtk::AccessibleState::Invalid);
            }
        }
    }
}

fn field_title(field: TagField) -> String {
    match field {
        TagField::Title => i18n("Title"),
        TagField::Artist => i18n("Artist"),
        TagField::Album => i18n("Album"),
        TagField::AlbumArtist => i18n("Album Artist"),
        TagField::Genre => i18n("Genre"),
        TagField::Date => i18n("Year"),
        TagField::Track => i18n("Track #"),
        TagField::Disc => i18n("Disc #"),
        TagField::Comment => i18n("Comment"),
    }
}

/// Sidebar page: album art (off-thread) + read-only file info.
fn build_sidebar_page(track: &Track) -> adw::NavigationPage {
    let sidebar_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_start(12)
        .margin_end(12)
        .margin_top(12)
        .margin_bottom(12)
        .build();

    sidebar_box.append(&build_art_box(&track.file_path));
    append_read_only_metadata_rows(&sidebar_box, track);

    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .hexpand(true)
        .vexpand(true)
        .child(&sidebar_box)
        .build();

    adw::NavigationPage::builder()
        .title(i18n("File Info"))
        .child(&scroll)
        .build()
}

/// Edge of the album-art picture in logical points; also the decode bound.
const ART_EDGE_PX: i32 = 120;

/// Centered album-art picture, filled off-thread from the embedded cover art.
fn build_art_box(file_path: &str) -> gtk::Box {
    let art_box = gtk::Box::builder()
        .halign(gtk::Align::Center)
        .margin_bottom(4)
        .build();
    let none = gtk::Image::builder()
        .icon_name("audio-x-generic-symbolic")
        .pixel_size(ART_EDGE_PX / 2)
        .width_request(ART_EDGE_PX)
        .height_request(ART_EDGE_PX)
        .css_classes(["card", "dim-label"])
        .build();
    none.update_property(&[gtk::accessible::Property::Label(&i18n("No album art"))]);
    art_box.append(&none);

    let path = file_path.to_string();
    let filled = art_box.downgrade();
    spawn_blocking_result(
        move || crate::library::metadata::extract_album_art(&path),
        move |bytes| {
            let (Some(data), Some(art_box)) = (bytes, filled.upgrade()) else {
                return;
            };
            // Bounded by the widget, not by the file: a 3000² embedded cover
            // decoded whole would sit in memory at ~36 MiB to fill 120 points.
            let edge = ART_EDGE_PX * art_box.scale_factor().max(1);
            if let Some(texture) =
                big_media_components::media::images::bytes_to_thumbnail(&data, edge)
            {
                let picture = gtk::Picture::builder()
                    .paintable(&texture)
                    .width_request(ART_EDGE_PX)
                    .height_request(ART_EDGE_PX)
                    .content_fit(gtk::ContentFit::Cover)
                    .css_classes(["card"])
                    .build();
                picture.update_property(&[gtk::accessible::Property::Label(&i18n("Album art"))]);
                art_box.remove(&none);
                art_box.append(&picture);
            }
        },
    );
    art_box
}

/// Read-only file metadata rows (label/value pairs) appended to the sidebar.
fn append_read_only_metadata_rows(sidebar_box: &gtk::Box, track: &Track) {
    for row in read_only_metadata_rows(track) {
        append_metadata_value_row(sidebar_box, &i18n(row.label), &row.value, row.is_file_path);
    }
}

/// One read-only "caption header + value" pair; `path` makes the value
/// char-wrapping + selectable (for long file paths).
fn append_metadata_value_row(sidebar_box: &gtk::Box, label: &str, value: &str, path: bool) {
    let field_label = gtk::Label::builder().label(label).xalign(0.0).build();
    field_label.add_css_class("caption");
    field_label.add_css_class("dim-label");
    sidebar_box.append(&field_label);

    let val = gtk::Label::builder()
        .label(value)
        .xalign(0.0)
        .wrap(true)
        .build();
    if path {
        val.set_wrap_mode(gtk::pango::WrapMode::Char);
        val.set_selectable(true);
        val.add_css_class("caption");
    }
    sidebar_box.append(&val);
}

/// Content page: editable metadata group + dirty detection + MusicBrainz button.
fn build_content_page(
    track: &Track,
    rows: &EditRows,
    save_button: &gtk::Button,
    sender: &ComponentSender<LibraryPanel>,
) -> (adw::NavigationPage, Option<TagEditorHandle>) {
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_start(16)
        .margin_end(16)
        .margin_top(12)
        .margin_bottom(16)
        .build();

    let group = BigPreferencesGroupSpec::new(i18n("Metadata")).build();
    for row in &rows.rows {
        group.add(row);
    }
    content.append(&group);

    connect_dirty_detection(save_button, rows);
    let editor_handle = maybe_add_musicbrainz_lookup(&content, track, rows, sender);
    load_file_tags(&track.file_path, rows, &group, &content);

    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .hexpand(true)
        .vexpand(true)
        .child(&content)
        .build();

    let page = adw::NavigationPage::builder()
        .title(i18n("Track Info"))
        .child(&scroll)
        .build();
    (page, editor_handle)
}

/// Fill the rows with the tags the file holds; until then nothing can be typed.
fn load_file_tags(
    file_path: &str,
    rows: &EditRows,
    group: &adw::PreferencesGroup,
    content: &gtk::Box,
) {
    content.set_sensitive(false);
    let path = file_path.to_owned();
    let rows = rows.clone();
    let (group, content) = (group.downgrade(), content.downgrade());
    spawn_blocking_result(
        move || crate::library::tags::read_tags(&path),
        move |tags| {
            let (Some(group), Some(content)) = (group.upgrade(), content.upgrade()) else {
                return;
            };
            let tags = match tags {
                Ok(tags) => tags,
                Err(error) => {
                    log::warn!("the tags of a song could not be read: {error}");
                    group.set_description(Some(&i18n("The tags of this file could not be read.")));
                    return;
                }
            };
            for (row, text) in rows.rows.iter().zip(&tags) {
                row.set_text(text);
            }
            if rows.in_file.set(tags).is_ok() {
                content.set_sensitive(true);
                rows.row(TagField::Title).grab_focus();
            }
        },
    );
}

/// Enable Save only while a row differs from the file and all can be written.
fn connect_dirty_detection(save_button: &gtk::Button, rows: &EditRows) {
    for row in &rows.rows {
        // Weak: the Save button holds the rows, and a row holding itself or the
        // button in its own handler outlives the dialog.
        let save_button = save_button.downgrade();
        let weak_rows = rows.rows.each_ref().map(ObjectExt::downgrade);
        let in_file = rows.in_file.clone();
        row.connect_changed(move |_| {
            let upgraded: Vec<_> = weak_rows
                .iter()
                .filter_map(glib::WeakRef::upgrade)
                .collect();
            let Ok(all) = <[adw::EntryRow; 9]>::try_from(upgraded) else {
                return;
            };
            let rows = EditRows {
                rows: all,
                in_file: in_file.clone(),
            };
            rows.mark_refused();
            if let Some(save_button) = save_button.upgrade() {
                save_button
                    .set_sensitive(rows.changes().is_some_and(|changes| !changes.is_empty()));
            }
        });
    }
}

/// Save → collect changes → emit `WriteTags` → close once the shell wrote them,
/// or say why it could not and keep what was typed.
fn wire_save(
    dialog: &big_gtk_kit::dialog::Dialog,
    save_button: &gtk::Button,
    banner: &adw::Banner,
    track: &Track,
    rows: &EditRows,
    sender: &ComponentSender<LibraryPanel>,
) {
    // Weak: the save button lives in the dialog; a strong clone is a
    // dialog ⇄ button ⇄ closure cycle that leaks the dialog after close.
    let (weak_dialog, banner) = (dialog.downgrade(), banner.downgrade());
    let rows = rows.clone();
    let out = sender.clone();
    let (outcome, outcomes) = async_channel::bounded(1);
    dialog.connect_closed({
        let outcomes = outcomes.clone();
        move |_| {
            outcomes.close();
        }
    });
    let track_id = track.id;
    let file_path = track.file_path.clone();
    save_button.connect_clicked(move |button| {
        button.set_sensitive(false);
        let Some(edits) = rows.changes() else {
            return;
        };
        rows.set_editable(false);
        let _ = out.output(LibraryPanelOutput::WriteTags {
            track_id,
            file_path: file_path.clone(),
            edits,
            outcome: outcome.clone(),
        });
        let (dialog, banner) = (weak_dialog.clone(), banner.clone());
        let (button, outcomes) = (button.downgrade(), outcomes.clone());
        let rows = rows.clone();
        glib::spawn_future_local(async move {
            let Ok(saved) = outcomes.recv().await else {
                return;
            };
            match saved {
                Ok(()) => {
                    if let Some(dialog) = dialog.upgrade() {
                        dialog.close();
                    }
                }
                Err(reason) => {
                    if let (Some(button), Some(banner)) = (button.upgrade(), banner.upgrade()) {
                        banner.set_title(&reason);
                        banner.set_revealed(true);
                        button.set_sensitive(true);
                        rows.set_editable(true);
                    }
                }
            }
        });
    });
}

/// Add the MusicBrainz lookup button only when a fillable field is missing and
/// the artist is known. Click emits `MusicBrainzLookup`; the shell replies with
/// a `MusicBrainzLookupResolved` input.
fn maybe_add_musicbrainz_lookup(
    content: &gtk::Box,
    track: &Track,
    rows: &EditRows,
    sender: &ComponentSender<LibraryPanel>,
) -> Option<TagEditorHandle> {
    let should_add_lookup = should_offer_musicbrainz_lookup(
        track.artist.is_some(),
        track.genre.is_some(),
        track.year.is_some(),
        track.track_number.is_some(),
    );
    if should_add_lookup {
        let musicbrainz_lookup_button = gtk::Button::builder()
            .label(i18n("Lookup from MusicBrainz"))
            .halign(gtk::Align::Center)
            .margin_top(4)
            .build();
        musicbrainz_lookup_button.add_css_class("pill");

        let out = sender.clone();
        let track_id = track.id;
        let track_for_lookup = Box::new(track.clone());
        musicbrainz_lookup_button.connect_clicked(move |button| {
            let _ = out.output(LibraryPanelOutput::MusicBrainzLookup(
                track_for_lookup.clone(),
            ));
            button.set_sensitive(false);
            button.set_label(&i18n("Searching…"));
        });
        content.append(&musicbrainz_lookup_button);
        Some(TagEditorHandle {
            track_id,
            lookup_button: musicbrainz_lookup_button.downgrade(),
            genre_row: rows.row(TagField::Genre).downgrade(),
            year_row: rows.row(TagField::Date).downgrade(),
            track_row: rows.row(TagField::Track).downgrade(),
        })
    } else {
        None
    }
}

/// Fill only the empty MusicBrainz-eligible rows; update the button to report
/// what (if anything) was found.
fn apply_musicbrainz_result(
    lookup_button: &gtk::Button,
    genre_row: &adw::EntryRow,
    year_row: &adw::EntryRow,
    track_row: &adw::EntryRow,
    found: big_media_runtime::Result<Option<crate::library::musicbrainz::MbMetadata>>,
) {
    let meta = match found {
        Ok(meta) => meta,
        Err(error) => {
            log::warn!("MusicBrainz lookup: {error}");
            lookup_button.set_label(&i18n("MusicBrainz could not be reached. Try Again"));
            lookup_button.set_sensitive(true);
            return;
        }
    };
    let genre_text = genre_row.text();
    let year_text = year_row.text();
    let track_number_text = track_row.text();
    let plan = musicbrainz_fill_plan(
        genre_text.as_str(),
        year_text.as_str(),
        track_number_text.as_str(),
        meta.as_ref(),
    );

    if let Some(genre) = plan.genre {
        genre_row.set_text(&genre);
    }
    if let Some(year) = plan.year {
        year_row.set_text(&year);
    }
    if let Some(track_number) = plan.track_number {
        track_row.set_text(&track_number);
    }
    lookup_button.set_label(&plan.lookup_button_label);
}
