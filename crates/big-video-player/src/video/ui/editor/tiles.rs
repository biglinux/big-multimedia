//! The pictures of the photos and videos to choose from, each read once it is
//! on screen.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use big_item_view::{
    Badge, Corner, Geometry, Glyph, IconFrame, IconSource, ItemContent, ItemPresenter, ItemView,
};
use big_media_engines::url::path_text;
use big_media_runtime::media::metadata_cache::duration;
use big_media_widgets::time::playback_time;
use big_video_converter::thumbnail;
use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};

use super::days::day_in_words;
use super::found::Found;
use crate::i18n::i18n;

/// The picture of a file, in pixels, and the room around it.
const PICTURE: (i32, i32) = (168, 126);
const AROUND: i32 = 6;
/// The highest number that fits on the mark of a chosen file.
const MOST_WRITTEN: u32 = 99;
/// Files read at once.
const MOST_READ: usize = 4;
/// Pictures kept, and how many files away from those on screen once there are
/// more.
const MOST_KEPT: usize = 400;
const NEAR: u32 = 100;

/// What was read of a file.
#[derive(Default)]
struct Look {
    picture: Option<gdk::Texture>,
    /// How long it lasts.
    seconds: Option<f64>,
}

/// The files chosen, numbered from 1 in the order a person chose them.
#[derive(Default)]
pub(super) struct Chosen(HashMap<PathBuf, u32>);

impl Chosen {
    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    pub(super) fn has(&self, path: &Path) -> bool {
        self.0.contains_key(path)
    }

    /// Choose each of `files` or leave it out, as is said beside it.
    pub(super) fn change<'a>(&mut self, files: impl Iterator<Item = (&'a Path, bool)>) {
        let mut last = self.0.values().copied().max().unwrap_or_default();
        for (path, is_chosen) in files {
            if !is_chosen {
                self.0.remove(path);
            } else if !self.has(path) {
                last += 1;
                self.0.insert(path.to_owned(), last);
            }
        }
        let mut numbers: Vec<_> = self.0.values_mut().collect();
        numbers.sort_unstable();
        for (number, kept) in (1..).zip(numbers) {
            *kept = number;
        }
    }

    pub(super) fn into_order(self) -> Vec<PathBuf> {
        let mut files: Vec<_> = self.0.into_iter().collect();
        files.sort_unstable_by_key(|(_, number)| *number);
        files.into_iter().map(|(path, _)| path).collect()
    }
}

#[derive(Default)]
pub(super) struct Tiles {
    files: RefCell<Rc<[Found]>>,
    pub(super) chosen: RefCell<Chosen>,
    /// Several can be chosen, and their order counts.
    is_numbered: bool,
    /// By the place in `files`, with nothing while it is read.
    looks: RefCell<HashMap<u32, Option<Look>>>,
    /// Counts the times other files were shown.
    turn: Cell<u32>,
    reading: Cell<usize>,
    view: glib::WeakRef<ItemView>,
}

impl Tiles {
    pub(super) fn new(is_numbered: bool) -> Rc<Self> {
        Rc::new(Self {
            is_numbered,
            ..Self::default()
        })
    }

    /// A view of them, empty at first.
    pub(super) fn view(self: &Rc<Self>) -> ItemView {
        let geometry = Geometry {
            picture_height: Some(PICTURE.1),
            title_lines: 1,
            // The end of a name is what tells it apart.
            title_ellipsize: pango::EllipsizeMode::Middle,
            subtitle: true,
            margin: (AROUND, AROUND),
            padding: 0,
            // The room between them starts a rubber band.
            hit_drawn_only: true,
            ..Geometry::grid(PICTURE.0 + 2 * AROUND, PICTURE.0)
        };
        let view = ItemView::new(Rc::new(Presenter(Rc::clone(self))), geometry);
        view.set_sections(true);
        view.set_toggle_selection(true);
        view.set_enable_rubberband(true);
        // A dialog keeps the motion that `ItemPresenter::tooltip` waits for.
        view.set_has_tooltip(true);
        let tiles = Rc::downgrade(self);
        view.connect_query_tooltip(move |view, x, y, is_keyboard, tooltip| {
            let at = view.position_at(f64::from(x), f64::from(y));
            let at = at.filter(|_| !is_keyboard);
            let file = at.and_then(|at| tiles.upgrade()?.file(at));
            let name = file.as_ref().and_then(|file| file.path.file_name());
            tooltip.set_text(name.map(OsStr::to_string_lossy).as_deref());
            name.is_some()
        });
        let tiles = Rc::downgrade(self);
        view.connect_visible_range_changed(move |_, shown| {
            if let Some(tiles) = tiles.upgrade() {
                tiles.forget_far_from(&shown);
                tiles.read_more();
            }
        });
        self.view.set(Some(&view));
        view
    }

    /// Show `files`. The view gets its model from who asked.
    pub(super) fn show(&self, files: &Rc<[Found]>) {
        self.turn.set(self.turn.get().wrapping_add(1));
        self.files.replace(Rc::clone(files));
        self.looks.take();
    }

    fn forget_far_from(&self, shown: &Range<u32>) {
        let mut looks = self.looks.borrow_mut();
        if looks.len() > MOST_KEPT {
            let near = shown.start.saturating_sub(NEAR)..shown.end + NEAR;
            looks.retain(|at, look| look.is_none() || near.contains(at));
        }
    }

    /// Read the next files on screen.
    fn read_more(self: &Rc<Self>) {
        let Some(view) = self.view.upgrade() else {
            return;
        };
        while self.reading.get() < MOST_READ {
            let mut shown = view.visible_range();
            let next = shown.find(|at| !self.looks.borrow().contains_key(at));
            let Some((at, file)) = next.and_then(|at| Some((at, self.file(at)?))) else {
                return;
            };
            self.looks.borrow_mut().insert(at, None);
            self.reading.set(self.reading.get() + 1);
            let (tiles, turn) = (Rc::downgrade(self), self.turn.get());
            glib::spawn_future_local(async move {
                let look = read(file).await;
                let Some(tiles) = tiles.upgrade() else {
                    return;
                };
                tiles.reading.set(tiles.reading.get() - 1);
                if tiles.turn.get() == turn {
                    tiles.looks.borrow_mut().insert(at, Some(look));
                    if let Some(view) = tiles.view.upgrade() {
                        view.refresh(at..at + 1);
                    }
                }
                tiles.read_more();
            });
        }
    }

    fn file(&self, at: u32) -> Option<Found> {
        self.files.borrow().get(at as usize).cloned()
    }

    /// What `file`, whose `look` may be known, is.
    fn about(file: &Found, look: Option<&Look>) -> String {
        if !file.is_video {
            return i18n("Photo");
        }
        match look.and_then(|look| look.seconds) {
            Some(seconds) => i18n("Video, {length}").replace("{length}", &playback_time(seconds)),
            None => i18n("Video"),
        }
    }
}

async fn read(file: Found) -> Look {
    let picture = thumbnail(file.path.clone()).await;
    if !file.is_video {
        return Look {
            picture,
            seconds: None,
        };
    }
    let seconds = gio::spawn_blocking(move || duration(&path_text(&file.path))).await;
    Look {
        picture,
        seconds: seconds.ok().flatten(),
    }
}

struct Presenter(Rc<Tiles>);

impl ItemPresenter for Presenter {
    fn content(&self, position: u32, _item: &glib::Object, out: &mut ItemContent) {
        let files = self.0.files.borrow();
        let Some(file) = files.get(position as usize) else {
            return;
        };
        let looks = self.0.looks.borrow();
        let look = looks.get(&position).and_then(Option::as_ref);
        out.icon = match look.map(|look| &look.picture) {
            Some(Some(picture)) => IconSource::Texture(picture.clone()),
            // None can be made of it.
            Some(None) if file.is_video => themed("video-x-generic-symbolic"),
            Some(None) => themed("image-x-generic-symbolic"),
            None => IconSource::None,
        };
        out.frame = IconFrame::Fill;
        let name = file.path.file_name().unwrap_or_default().to_string_lossy();
        let about = Tiles::about(file, look);
        out.accessible_label = Some(format!("{about}, {name}"));
        let chosen = self.0.chosen.borrow();
        let number = chosen.0.get(&file.path);
        if let Some(number) = number {
            let is_written = self.0.is_numbered && *number <= MOST_WRITTEN;
            out.badges.push(Badge {
                corner: Corner::TopStart,
                fill: gdk::RGBA::new(0.0, 0.0, 0.0, 0.75),
                glyph: if is_written {
                    Glyph::Text(number.to_string())
                } else {
                    Glyph::Icon("object-select-symbolic".into())
                },
            });
        }
        let number = number.filter(|_| self.0.is_numbered);
        out.accessible_description = number.map(|number| {
            i18n("Number {number} of those chosen").replace("{number}", &number.to_string())
        });
        out.title = name.into_owned();
        out.subtitle = Some(about);
        if file.is_video {
            out.badges.push(Badge {
                corner: Corner::BottomEnd,
                fill: gdk::RGBA::new(0.0, 0.0, 0.0, 0.55),
                glyph: Glyph::Icon("media-playback-start-symbolic".into()),
            });
        }
    }

    fn section_title(&self, position: u32, _item: &glib::Object) -> Option<String> {
        self.0.file(position)?.time().as_ref().map(day_in_words)
    }
}

fn themed(name: &str) -> IconSource {
    IconSource::Gicon(gio::ThemedIcon::new(name).upcast())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_numbered_as_they_are_chosen() {
        let mut chosen = Chosen::default();
        let mut change = |files: &[(&str, bool)]| {
            let files = files.iter();
            chosen.change(files.map(|(path, is_chosen)| (Path::new(path), *is_chosen)));
        };
        change(&[("c", true)]);
        change(&[("a", true), ("b", true), ("c", true)]);
        change(&[("a", false)]);
        change(&[("d", true), ("a", true)]);
        assert_eq!(chosen.0[Path::new("b")], 2);
        assert_eq!(chosen.into_order(), ["c", "b", "d", "a"].map(PathBuf::from));
    }
}
