//! The panel's "Recent" page.

use super::*;
use big_media_components::text::search_text;
use big_media_widgets::feedback::context_popover::{
    BigContextPopover, open_context_menu_on_pointer,
};
use big_relm4_components::task::spawn_blocking_result;

/// The last videos opened, as cards: picture, name and length. A click
/// opens one. Pictures and lengths come off the main loop. The search above
/// them filters as it is typed, over every file the store keeps (50); with
/// nothing typed the most recent twelve show.
pub(super) fn recent_page(columns: usize, sender: &ComponentSender<VideoShell>) -> gtk::Widget {
    let page = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .build();
    let weak_page = page.downgrade();
    let sender = sender.clone();
    // The history file may sit on a slow or stale home mount.
    spawn_blocking_result(
        || {
            crate::recent::load_recent_for("video")
                .into_iter()
                .map(|entry| entry.path)
                .collect()
        },
        move |entries| {
            if let Some(page) = weak_page.upgrade() {
                fill_recent_page(&page, entries, columns, &sender);
            }
        },
    );
    page.upcast()
}

/// Enough to find the recent one without a list to scroll through.
const SHOWN: usize = 12;

fn fill_recent_page(
    page: &gtk::Box,
    paths: Vec<String>,
    columns: usize,
    sender: &ComponentSender<VideoShell>,
) {
    if paths.is_empty() {
        show_no_recent(page);
        return;
    }
    let grid = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .min_children_per_line(u32::try_from(columns.max(2)).unwrap_or(2))
        .max_children_per_line(u32::try_from(columns.max(2)).unwrap_or(2))
        .column_spacing(8)
        .row_spacing(8)
        .build();
    let shown = Rc::new(ShownCards::new(&paths));
    let (search, empty) = recent_search(&grid, &shown, sender);
    for (index, path) in paths.into_iter().enumerate() {
        let card = recent_card(path.clone(), sender);
        offer_removal(&card, path, index, &grid, &shown, &search, sender);
        // Tab moves between the cards, not the flow box's own cells.
        let cell = gtk::FlowBoxChild::builder()
            .name(index.to_string())
            .focusable(false)
            .child(&card)
            .build();
        grid.append(&cell);
    }
    page.append(&search);
    page.append(&empty);
    page.append(&grid);
}

fn show_no_recent(page: &gtk::Box) {
    page.append(
        &gtk::Label::builder()
            .label(i18n("No Recent Files"))
            .css_classes(["dim-label"])
            .margin_top(24)
            .margin_bottom(24)
            .build(),
    );
}

/// "Remove From Recent" on `card`, the one at `index`: its context menu, by
/// pointer or keys, and Delete.
fn offer_removal(
    card: &gtk::Button,
    path: String,
    index: usize,
    grid: &gtk::FlowBox,
    shown: &Rc<ShownCards>,
    search: &gtk::SearchEntry,
    sender: &ComponentSender<VideoShell>,
) {
    let (shown, search) = (Rc::downgrade(shown), search.downgrade());
    let (weak_card, grid) = (card.downgrade(), grid.downgrade());
    let sender = sender.clone();
    let remove: Rc<dyn Fn()> = Rc::new(move || {
        let (shown, search, sender) = (shown.clone(), search.clone(), sender.clone());
        let (card, grid) = (weak_card.clone(), grid.clone());
        let path = path.clone();
        spawn_blocking_result(
            move || crate::recent::remove_recent_for("video", &path),
            move |removed| {
                if let Err(error) = removed {
                    log::warn!("recent: could not remove a file: {error}");
                    let _ = sender.input_sender().send(VideoShellInput::Notify(i18n(
                        "Could not remove the file from the recent ones. Try again.",
                    )));
                    return;
                }
                let (Some(shown), Some(search)) = (shown.upgrade(), search.upgrade()) else {
                    return;
                };
                let focused = card.upgrade().is_some_and(|card| card.has_focus());
                let place = shown.places.borrow()[index];
                shown.names.borrow_mut()[index] = None;
                search.emit_by_name::<()>("search-changed", &[]);
                if focused {
                    let next = grid.upgrade().zip(place);
                    match next.and_then(|(grid, place)| shown.card_at(&grid, place)) {
                        Some(card) => card.grab_focus(),
                        None => search.grab_focus(),
                    };
                }
            },
        );
    });
    let open_menu = {
        let remove = Rc::clone(&remove);
        move |card: &gtk::Widget, x, y| {
            let menu = BigContextPopover::new(false);
            let remove = Rc::clone(&remove);
            menu.append_button(i18n("Remove From Recent"), &[], move || remove());
            menu.popup_at(card, x, y);
            true
        }
    };
    open_context_menu_on_pointer(card, open_menu.clone());
    let keys = gtk::ShortcutController::new();
    keys.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("Menu|<Shift>F10"),
        Some(gtk::CallbackAction::new(move |card, _| {
            open_menu(
                card,
                f64::from(card.width()) / 2.0,
                f64::from(card.height()) / 2.0,
            );
            glib::Propagation::Stop
        })),
    ));
    keys.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("Delete|KP_Delete"),
        Some(gtk::CallbackAction::new(move |_, _| {
            remove();
            glib::Propagation::Stop
        })),
    ));
    card.add_controller(keys);
}

/// One recent file as a card that opens it; its picture and length load off
/// the main loop, except for streams.
fn recent_card(path: String, sender: &ComponentSender<VideoShell>) -> gtk::Button {
    // Without the extension, as the Files and Playlist lists name videos.
    let name = crate::media::playlist::display_name(&path);
    let (frame, picture, placeholder, length) = card_frame(&path);
    let label = gtk::Label::builder()
        .label(&name)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(1)
        .build();
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .build();
    content.append(&frame);
    // Two videos of one name differ in their folder.
    let place = big_media_engines::url::media_path(&path)
        .parent()
        .map_or_default(|folder| folder.to_string_lossy().into_owned());
    let place_label = gtk::Label::builder()
        .label(&place)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::Start)
        .max_width_chars(1)
        .css_classes(["caption", "dim-label"])
        .build();
    let texts = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .build();
    texts.append(&label);
    texts.append(&place_label);
    content.append(&texts);
    let card = gtk::Button::builder()
        .child(&content)
        .tooltip_text(&path)
        .css_classes(["recent-card"])
        .build();
    card.update_property(&[
        gtk::accessible::Property::Label(&name),
        gtk::accessible::Property::Description(&place),
    ]);
    {
        let sender = sender.clone();
        let path = path.clone();
        card.connect_clicked(move |_| {
            let _ = sender
                .input_sender()
                .send(VideoShellInput::OpenFiles(vec![path.clone()]));
            let _ = sender.input_sender().send(VideoShellInput::ClosePanel);
        });
    }
    if !playback::is_remote_uri(&path) {
        let answered = CardMedia {
            card: card.downgrade(),
            place: place_label.downgrade(),
            picture: picture.downgrade(),
            placeholder: placeholder.downgrade(),
            length: length.downgrade(),
        };
        answered.load(path);
    }
    card
}

/// The card's picture area: a placeholder icon for the kind of file, the
/// picture once decoded, and the length in a corner.
fn card_frame(path: &str) -> (gtk::Overlay, gtk::Picture, gtk::Image, gtk::Label) {
    let picture = gtk::Picture::builder()
        .content_fit(gtk::ContentFit::Cover)
        .css_classes(["recent-thumb"])
        .build();
    let length = gtk::Label::builder()
        .halign(gtk::Align::End)
        .valign(gtk::Align::End)
        .margin_end(6)
        .margin_bottom(6)
        .visible(false)
        .css_classes(["recent-length"])
        .build();
    // Until a picture comes, and for what has none (music opened here,
    // streams): what kind of file it is.
    let audio = gtk::gio::content_type_guess(Some(path), None)
        .0
        .starts_with("audio/");
    let placeholder = gtk::Image::builder()
        .icon_name(if audio {
            "audio-x-generic-symbolic"
        } else {
            "video-x-generic-symbolic"
        })
        .pixel_size(32)
        .css_classes(["dim-label"])
        .build();
    // The box sets the height; the picture, not measured, fills it (a
    // picture's own size would make video cards taller than music ones).
    let size = gtk::Box::builder().height_request(90).build();
    let frame = gtk::Overlay::builder().child(&size).build();
    frame.add_overlay(&picture);
    frame.set_measure_overlay(&picture, false);
    frame.add_overlay(&placeholder);
    frame.add_overlay(&length);
    (frame, picture, placeholder, length)
}

/// What a card shows once its file answers.
struct CardMedia {
    card: glib::WeakRef<gtk::Button>,
    place: glib::WeakRef<gtk::Label>,
    picture: glib::WeakRef<gtk::Picture>,
    placeholder: glib::WeakRef<gtk::Image>,
    length: glib::WeakRef<gtk::Label>,
}

impl CardMedia {
    /// The picture and length of `path`, decoded and probed off the main loop,
    /// or that nothing is there. Its drive may take long to answer.
    fn load(self, path: String) {
        glib::spawn_future_local(async move {
            let probed = path.clone();
            let missing = gtk::gio::spawn_blocking(move || {
                !big_media_engines::url::media_path(&probed).exists()
            })
            .await
            .unwrap_or(false);
            if missing {
                self.show_missing();
                return;
            }
            let texture = crate::media::thumbnail::load_texture(path.clone()).await;
            if let (Some(texture), Some(picture)) = (texture, self.picture.upgrade()) {
                picture.set_paintable(Some(&texture));
                if let Some(placeholder) = self.placeholder.upgrade() {
                    placeholder.set_visible(false);
                }
            }
            let seconds = gtk::gio::spawn_blocking(move || {
                crate::media::playlist::probe_metadata_cached(&path)
                    .and_then(|meta| meta.duration_secs)
            })
            .await
            .ok()
            .flatten()
            .filter(|seconds| *seconds > 0.0);
            if let (Some(seconds), Some(length)) = (seconds, self.length.upgrade()) {
                length.set_label(&big_media_components::time::duration_hms(seconds));
                length.set_visible(true);
            }
        });
    }

    fn show_missing(&self) {
        let (Some(card), Some(place)) = (self.card.upgrade(), self.place.upgrade()) else {
            return;
        };
        let text = i18n("File not found");
        place.set_label(&text);
        card.update_property(&[gtk::accessible::Property::Description(&text)]);
    }
}

/// The search over every kept name: it filters the grid as it is typed, says
/// when nothing matches, and Escape on an empty search closes the panel.
fn recent_search(
    grid: &gtk::FlowBox,
    shown: &Rc<ShownCards>,
    sender: &ComponentSender<VideoShell>,
) -> (gtk::SearchEntry, gtk::Label) {
    let search = gtk::SearchEntry::builder()
        .placeholder_text(i18n("Search recent files"))
        .search_delay(0)
        .build();
    search.update_property(&[gtk::accessible::Property::Label(&i18n(
        "Search recent files",
    ))]);
    // Typing starts the search: focus it once the page is on screen.
    search.connect_map(|search| {
        let search = search.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(search) = search.upgrade() {
                search.grab_focus();
            }
        });
    });
    let empty = gtk::Label::builder()
        .label(i18n("No recent file matches"))
        .css_classes(["dim-label"])
        .margin_top(12)
        .margin_bottom(12)
        .visible(false)
        .build();
    filter_recent(grid, &search, shown, &empty);
    // A search entry keeps Escape to itself: the first clears what was
    // typed, the next closes the panel as Escape does elsewhere.
    search.connect_stop_search({
        let sender = sender.clone();
        move |search| {
            if search.text().is_empty() {
                let _ = sender.input_sender().send(VideoShellInput::ClosePanel);
            } else {
                search.set_text("");
            }
        }
    });
    (search, empty)
}

/// Which cards of the page show, and in what order.
struct ShownCards {
    /// The name of each card by its index, as searches read it; `None` once
    /// removed.
    names: RefCell<Vec<Option<String>>>,
    /// The place of each card among those shown.
    places: RefCell<Vec<Option<usize>>>,
}

impl ShownCards {
    fn new(paths: &[String]) -> Self {
        let names: Vec<Option<String>> = paths
            .iter()
            .map(|path| Some(search_text(&crate::media::playlist::display_name(path))))
            .collect();
        Self {
            places: RefCell::new(card_places(&names, "")),
            names: RefCell::new(names),
        }
    }

    fn place(&self, cell: &gtk::FlowBoxChild) -> Option<usize> {
        let index: usize = cell.widget_name().parse().ok()?;
        self.places.borrow().get(index).copied().flatten()
    }

    /// The card shown at `place` in `grid`, else the last one before it.
    fn card_at(&self, grid: &gtk::FlowBox, place: usize) -> Option<gtk::Widget> {
        (0..)
            .map_while(|at| grid.child_at_index(at))
            .filter_map(|cell| Some((self.place(&cell).filter(|at| *at <= place)?, cell)))
            .max_by_key(|(at, _)| *at)
            .and_then(|(_, cell)| cell.child())
    }
}

/// Show the first `SHOWN` cards, or every one whose name matches the search
/// with the closest first, and the empty label when none does.
fn filter_recent(
    grid: &gtk::FlowBox,
    search: &gtk::SearchEntry,
    shown: &Rc<ShownCards>,
    empty: &gtk::Label,
) {
    grid.set_filter_func({
        let shown = Rc::clone(shown);
        move |cell| shown.place(cell).is_some()
    });
    grid.set_sort_func({
        let shown = Rc::clone(shown);
        move |a, b| shown.place(a).cmp(&shown.place(b)).into()
    });
    search.connect_search_changed({
        let grid = grid.downgrade();
        let empty = empty.downgrade();
        let shown = Rc::clone(shown);
        move |search| {
            let (Some(grid), Some(empty)) = (grid.upgrade(), empty.upgrade()) else {
                return;
            };
            let places = card_places(&shown.names.borrow(), &search.text());
            empty.set_label(&if shown.names.borrow().iter().all(Option::is_none) {
                i18n("No Recent Files")
            } else {
                i18n("No recent file matches")
            });
            empty.set_visible(places.iter().all(Option::is_none));
            shown.places.replace(places);
            grid.invalidate_sort();
            grid.invalidate_filter();
        }
    });
}

/// The place of each of `names`, most recent first, for what is typed: nothing
/// shows the first [`SHOWN`]; else the names where it starts a word come
/// before those that hold it anywhere, then those with its letters in order.
fn card_places(names: &[Option<String>], typed: &str) -> Vec<Option<usize>> {
    let query = search_text(typed.trim());
    let mut ranked: Vec<(usize, usize)> = names
        .iter()
        .enumerate()
        .filter_map(|(index, name)| Some((match_rank(&query, name.as_deref()?)?, index)))
        .collect();
    ranked.sort_unstable();
    if query.is_empty() {
        ranked.truncate(SHOWN);
    }
    let mut places = vec![None; names.len()];
    for (place, (_, index)) in ranked.into_iter().enumerate() {
        places[index] = Some(place);
    }
    places
}

fn match_rank(query: &str, name: &str) -> Option<usize> {
    let starts_word = name.match_indices(query).any(|(at, _)| {
        !name[..at]
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric)
    });
    if starts_word {
        Some(0)
    } else if name.contains(query) {
        Some(1)
    } else {
        crate::media::playlist::fuzzy_match(query, name).map(|_| 2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closest_names_come_first() {
        let names = [
            "Dia na praia com a avó",
            "Contradança",
            "Dança de Salão",
            "Holiday",
        ];
        let mut names: Vec<Option<String>> =
            names.iter().map(|name| Some(search_text(name))).collect();
        assert_eq!(
            card_places(&names, " danca "),
            [Some(2), Some(1), Some(0), None]
        );
        names[2] = None;
        assert_eq!(card_places(&names, "danca"), [Some(1), Some(0), None, None]);
    }

    #[test]
    fn untyped_search_shows_the_latest() {
        let mut names = vec![Some("video".to_owned()); SHOWN + 2];
        names[0] = None;
        let places = card_places(&names, "");
        assert_eq!(places[0], None);
        assert_eq!(places[1], Some(0));
        assert_eq!(places[SHOWN], Some(SHOWN - 1));
        assert_eq!(places[SHOWN + 1], None);
    }
}
