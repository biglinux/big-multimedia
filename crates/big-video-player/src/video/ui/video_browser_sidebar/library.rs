//! The Files tab's library: the person's video folders (Videos, Downloads and
//! the home folder unless chosen otherwise, plus removable drives while they
//! are plugged in), a search across them, and the page to choose them.
//!
//! BigSearch's index daemon answers when it runs: a search is one name query
//! and a folder's count one `list` query. Folders it does not index, or no
//! daemon at all, are scanned here instead, and searched for a while without
//! reading the disk again.
//!
//! The protocol is one JSON line each way over the user's own Unix socket
//! (`$XDG_RUNTIME_DIR/biglinux/indexd.sock`, as `big-indexd-client` defines
//! it); only the requests and reply fields used here are spoken, and replies
//! are data from another process: only absolute paths to videos that are
//! there now are shown.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use adw::prelude::*;
use big_gtk_kit::tooltip;
use big_media_app::files::{abbreviate_home, file_name, mounted_drives};
use big_media_data::i18n::{i18n, ni18n};
use big_media_data::settings::keys;
use big_media_runtime::media::{playlist, thumbnail};
use big_os_kit::settings::{UserDir, home_dir, runtime_dir_checked, user_dir};
use big_relm4_components::layout::widget_container::clear_box_children;
use gtk::{gio, glib};

use super::views::Names;
use super::{BrowserState, VideoBrowserSidebarOutput};
use crate::video::ui::video_shell::focus_first;

/// Search results listed; a search that wants more is better narrowed.
const SHOWN: usize = 40;
/// `.ts` files read to tell a transport stream from TypeScript, per folder.
const TS_READ: usize = 200;
/// A daemon that does not answer quickly is left out, not waited on.
const TIMEOUT: Duration = Duration::from_secs(3);

/// A search answered sooner than this shows no spinner, which would only blink.
const SPINNER_DELAY: Duration = Duration::from_millis(300);

/// How long a scanned folder answers searches before it is read again: a name
/// typed at an easy pace, not the changes other programs make meanwhile.
const SCAN_KEPT: Duration = Duration::from_secs(30);

/// The videos of each scanned folder, and when it was read.
pub(super) type Scans = HashMap<String, (Instant, Vec<String>)>;

// Folders

/// The folders the library shows and searches: the chosen ones, else Videos,
/// Downloads and the home folder (those that exist).
pub(super) fn folders(settings: &big_media_data::settings::Settings) -> Vec<String> {
    // A JSON list: the settings file keeps one line per key.
    serde_json::from_str::<Vec<String>>(&settings.get_string(keys::VIDEO_LIBRARY_FOLDERS))
        .ok()
        .filter(|chosen| !chosen.is_empty())
        .unwrap_or_else(default_folders)
}

fn default_folders() -> Vec<String> {
    let mut found = Vec::new();
    for dir in [
        user_dir(UserDir::Videos),
        user_dir(UserDir::Downloads),
        home_dir(),
    ]
    .into_iter()
    .flatten()
    {
        let is_dir = dir.is_dir();
        let dir = big_media_engines::url::path_text(&dir).into_owned();
        if is_dir && !found.contains(&dir) {
            found.push(dir);
        }
    }
    found
}

fn save_folders(state: &Rc<BrowserState>, folders: &[String]) {
    // The defaults are stored as nothing, so a changed Videos folder follows.
    let value = if folders == default_folders().as_slice() {
        String::new()
    } else {
        serde_json::to_string(folders).unwrap_or_default()
    };
    let _ = state
        .settings
        .put_string(keys::VIDEO_LIBRARY_FOLDERS, &value);
    state.forget_library();
}

impl BrowserState {
    /// Let the next search and count read the library again. A search under way
    /// keeps the scans it began with to itself.
    pub(super) fn forget_library(&self) {
        self.scanned.take();
        self.counts.borrow_mut().clear();
    }
}

/// The library folders `chosen`, then the drives not among them.
fn with_drives(mut chosen: Vec<String>) -> Vec<String> {
    for drive in mounted_drives() {
        let drive = big_media_engines::url::path_text(&drive).into_owned();
        if !chosen.contains(&drive) {
            chosen.push(drive);
        }
    }
    chosen
}

/// Whether `dir` is one of the places: a library folder or a drive.
pub(super) fn is_place(settings: &big_media_data::settings::Settings, dir: &str) -> bool {
    with_drives(folders(settings))
        .iter()
        .any(|place| place == dir)
}

fn is_under(path: &str, dir: &str) -> bool {
    let (path, dir) = (
        big_media_engines::url::media_path(path),
        big_media_engines::url::media_path(dir),
    );
    path != dir && path.starts_with(&dir)
}

fn place_name(dir: &str) -> String {
    let path = big_media_engines::url::media_path(dir);
    if home_dir().as_deref() == Some(&*path) {
        return i18n("Home");
    }
    file_name(&path)
}

fn place_icon(dir: &str) -> &'static str {
    let path = &*big_media_engines::url::media_path(dir);
    if home_dir().as_deref() == Some(path) {
        "user-home-symbolic"
    } else if user_dir(UserDir::Videos).as_deref() == Some(path) {
        "folder-videos-symbolic"
    } else if user_dir(UserDir::Downloads).as_deref() == Some(path) {
        "folder-download-symbolic"
    } else if dir.starts_with("/run/media/") {
        "drive-removable-media-symbolic"
    } else {
        "folder-symbolic"
    }
}

// The daemon

/// The socket, as `big_indexd_client::default_socket`: never a shared
/// directory, where another account could answer in the daemon's place.
fn socket() -> Option<PathBuf> {
    runtime_dir_checked().map(|runtime| runtime.join("biglinux").join("indexd.sock"))
}

#[derive(serde::Deserialize, Default)]
struct Reply {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    hits: Vec<Hit>,
    #[serde(default)]
    total: usize,
    #[serde(default)]
    capabilities: Vec<String>,
    #[serde(default)]
    roots: Vec<Root>,
}

#[derive(serde::Deserialize)]
struct Hit {
    path: String,
    #[serde(default)]
    available: bool,
    /// Its media type, from a daemon that has `mime-filter`.
    #[serde(default)]
    mime: String,
}

#[derive(serde::Deserialize)]
struct Root {
    path: String,
}

fn ask(socket: &Path, request: &serde_json::Value) -> Option<Reply> {
    let stream = UnixStream::connect(socket).ok()?;
    stream.set_read_timeout(Some(TIMEOUT)).ok()?;
    stream.set_write_timeout(Some(TIMEOUT)).ok()?;
    let mut writer = stream.try_clone().ok()?;
    writeln!(writer, "{request}").ok()?;
    let mut line = String::new();
    // The reply is one line; a runaway one is not read to the end.
    BufReader::new(stream.take(8 * 1024 * 1024))
        .read_line(&mut line)
        .ok()?;
    serde_json::from_str(line.trim()).ok()
}

/// What the daemon offers this session: where it indexes, whether its
/// `list` mode filters inside the index (an older one answers empty), and
/// whether it knows each file's media type.
struct Daemon {
    socket: PathBuf,
    roots: Vec<String>,
    lists: bool,
    types: bool,
}

impl Daemon {
    fn find(socket: &Path) -> Option<Self> {
        let status = ask(socket, &serde_json::json!({ "v": 2, "cmd": "status" }))?;
        let roots = ask(socket, &serde_json::json!({ "v": 2, "cmd": "sources" }))
            .map_or_default(|reply| reply.roots.into_iter().map(|root| root.path).collect());
        Some(Self {
            socket: socket.to_path_buf(),
            roots,
            lists: status.capabilities.iter().any(|c| c == "list-filtered"),
            types: status.capabilities.iter().any(|c| c == "mime-filter"),
        })
    }

    fn indexes(&self, dir: &str) -> bool {
        self.roots
            .iter()
            .any(|root| dir == root || is_under(dir, root))
    }

    fn query(&self, q: &str, mode: &str, filter: serde_json::Value, limit: usize) -> Option<Reply> {
        let reply = ask(
            &self.socket,
            &serde_json::json!({
                "v": 2,
                "cmd": "query",
                "q": q,
                "mode": mode,
                "filter": filter,
                "page": { "offset": 0, "limit": limit },
            }),
        )?;
        (reply.kind == "query").then_some(reply)
    }
}

/// A hit the player can open: an absolute path to a video that is there now
/// (a hit on an unplugged disk is not).
fn openable(hit: &Hit) -> bool {
    hit.available && Path::new(&hit.path).is_absolute() && playlist::is_video_file(&hit.path)
}

/// Videos under `dir` whose names hold `q` (every one, in the `list` mode):
/// the first `limit` the player can open, and how many there are.
///
/// A daemon that knows media types is asked for `video/*`: it has already
/// told a transport stream from TypeScript, and finds a video with no
/// extension. An older one is asked by extension, `.ts` apart and each one
/// read here: TypeScript files would fill the answer in place of videos.
fn videos(
    daemon: &Daemon,
    q: &str,
    mode: &str,
    dir: &str,
    limit: usize,
) -> Option<(Vec<String>, usize)> {
    if daemon.types {
        let filter = serde_json::json!({ "mime": ["video/*"], "under": dir });
        let reply = daemon.query(q, mode, filter, limit)?;
        let paths = reply
            .hits
            .into_iter()
            .filter(|hit| {
                hit.available
                    && Path::new(&hit.path).is_absolute()
                    && hit.mime.starts_with("video/")
            })
            .map(|hit| hit.path)
            .collect();
        return Some((paths, reply.total));
    }
    let others: Vec<&str> = playlist::VIDEO_EXTENSIONS
        .iter()
        .copied()
        .filter(|ext| *ext != "ts")
        .collect();
    let filter = serde_json::json!({ "ext": others, "under": dir });
    let reply = daemon.query(q, mode, filter, limit)?;
    let mut total = reply.total;
    let mut paths: Vec<String> = reply
        .hits
        .into_iter()
        .filter(openable)
        .map(|hit| hit.path)
        .collect();
    let filter = serde_json::json!({ "ext": ["ts"], "under": dir });
    if let Some(reply) = daemon.query(q, mode, filter, TS_READ) {
        let streams: Vec<String> = reply
            .hits
            .into_iter()
            .filter(openable)
            .map(|hit| hit.path)
            .collect();
        total += streams.len();
        paths.extend(streams);
    }
    paths.truncate(limit);
    Some((paths, total))
}

// Searching

/// What a search found: the first [`SHOWN`] videos, and how many there are.
#[derive(Default)]
struct Found {
    paths: Vec<String>,
    total: usize,
}

/// Videos in `folders` whose name matches `query`, in lowercase: the daemon for
/// what it indexes, a scan (kept in `scanned`) for the rest and for what the
/// daemon failed to answer.
fn search(
    daemon: Option<&Daemon>,
    folders: &[String],
    query: &str,
    scanned: &Mutex<Scans>,
) -> Found {
    // A folder inside another chosen one would only count its videos twice.
    let outer = folders
        .iter()
        .filter(|dir| !folders.iter().any(|other| is_under(dir, other)));
    let (indexed, mut rest): (Vec<&String>, Vec<&String>) =
        outer.partition(|dir| daemon.is_some_and(|daemon| daemon.indexes(dir)));
    let mut found = Found::default();
    let mut answering = daemon;
    for dir in indexed {
        let answer = answering.and_then(|daemon| videos(daemon, query, "name", dir, SHOWN));
        if let Some((paths, total)) = answer {
            found.paths.extend(paths);
            found.total += total;
        } else {
            // Each question more could wait [`TIMEOUT`] again.
            answering = None;
            rest.push(dir);
        }
    }
    found.paths.truncate(SHOWN);
    if rest.is_empty() {
        return found;
    }
    // Held while folders are read: a search typed meanwhile waits for that
    // reading instead of starting its own.
    let mut scanned = scanned.lock().unwrap_or_else(PoisonError::into_inner);
    scanned.retain(|_, (read, _)| read.elapsed() < SCAN_KEPT);
    for dir in rest {
        let (_, files) = scanned.entry(dir.clone()).or_insert_with(|| {
            let files = playlist::scan_folder_recursive(&big_media_engines::url::media_path(dir))
                .files
                .into_iter()
                .filter(|path| playlist::is_video_file(path))
                .collect();
            (Instant::now(), files)
        });
        let matches: Vec<&String> = files
            .iter()
            .filter(|path| {
                let name = playlist::display_name(path).to_lowercase();
                name.contains(query) || playlist::fuzzy_match(query, &name).is_some()
            })
            .collect();
        found.total += matches.len();
        found.paths.extend(matches.into_iter().cloned());
    }
    found.paths.truncate(SHOWN);
    found
}

/// Videos in each folder, when the daemon can count them.
fn count(daemon: &Daemon, dir: &str) -> Option<usize> {
    (daemon.lists && daemon.indexes(dir))
        .then(|| videos(daemon, "", "list", dir, 1))
        .flatten()
        .map(|(_, total)| total)
}

// The places page

/// With no folder open: the library's folders and the drives plugged in,
/// then "Choose Folders…". Each opens in the browser.
pub(super) fn build_places(state: &Rc<BrowserState>) {
    let page = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_start(8)
        .margin_end(8)
        .margin_bottom(8)
        .build();
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    let mut counts: Vec<(String, adw::ActionRow)> = Vec::new();
    for dir in &with_drives(folders(&state.settings)) {
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&place_name(dir)))
            .subtitle(glib::markup_escape_text(dir))
            .subtitle_lines(1)
            .activatable(true)
            .build();
        row.add_prefix(&gtk::Image::from_icon_name(place_icon(dir)));
        row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        {
            let state = state.clone();
            let dir = dir.clone();
            big_gtk_kit::list::offer_activation(&row);
            row.connect_activated(move |_| state.navigate_to_folder(&dir));
        }
        list.append(&row);
        counts.push((dir.clone(), row));
    }
    let choose = adw::ActionRow::builder()
        .title(i18n("Choose Folders…"))
        .activatable(true)
        .build();
    choose.add_prefix(&gtk::Image::from_icon_name("folder-new-symbolic"));
    {
        let state = state.clone();
        big_gtk_kit::list::offer_activation(&choose);
        choose.connect_activated(move |_| {
            state.customizing.set(true);
            state.rebuild();
        });
    }
    list.append(&choose);
    page.append(&list);
    let places = scrolled(&page);
    state.places.replace(Some(places.downgrade()));
    if let Some(container) = state.container() {
        container.append(&places);
    }
    fill_counts(state, counts);
}

/// "35 videos" under each place the daemon can count, off the main loop.
fn fill_counts(state: &Rc<BrowserState>, rows: Vec<(String, adw::ActionRow)>) {
    let known = state.counts.borrow().clone();
    let show = |row: &adw::ActionRow, dir: &str, count: usize| {
        let text = super::video_count_text(count);
        row.set_subtitle(&glib::markup_escape_text(&format!("{text} · {dir}")));
    };
    let mut wanted = Vec::new();
    for (dir, row) in &rows {
        match known.get(dir) {
            Some(count) => show(row, dir, *count),
            None => wanted.push(dir.clone()),
        }
    }
    if wanted.is_empty() {
        return;
    }
    let state = Rc::downgrade(state);
    let rows: Vec<(String, glib::WeakRef<adw::ActionRow>)> = rows
        .into_iter()
        .map(|(dir, row)| (dir, row.downgrade()))
        .collect();
    glib::spawn_future_local(async move {
        let counted = gio::spawn_blocking(move || {
            let Some(daemon) = socket().and_then(|socket| Daemon::find(&socket)) else {
                return Vec::new();
            };
            wanted
                .into_iter()
                .filter_map(|dir| count(&daemon, &dir).map(|count| (dir, count)))
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_default();
        let Some(state) = state.upgrade() else {
            return;
        };
        state.counts.borrow_mut().extend(counted.iter().cloned());
        for (dir, count) in counted {
            if let Some(row) = rows
                .iter()
                .find(|(row_dir, _)| *row_dir == dir)
                .and_then(|(_, row)| row.upgrade())
            {
                show(&row, &dir, count);
            }
        }
    });
}

// The search results

/// The section of search results across the library: hidden until a search.
pub(super) fn build_results(state: &Rc<BrowserState>) -> gtk::Box {
    let section = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .margin_start(8)
        .margin_end(8)
        .margin_bottom(8)
        .visible(false)
        .build();
    state.results.replace(Some(section.downgrade()));
    section
}

/// Search the library for `query` (already lowercased) and fill the results,
/// leaving out what the open folder lists already. With a folder open they
/// are "in your other folders"; on the places page they replace the places.
/// Stale answers, for a query typed over since, are dropped.
pub(super) fn refresh(state: &Rc<BrowserState>, query_text: String) {
    let section = state
        .results
        .borrow()
        .as_ref()
        .and_then(glib::WeakRef::upgrade);
    let places = state
        .places
        .borrow()
        .as_ref()
        .and_then(glib::WeakRef::upgrade);
    let searching = query_text.chars().count() >= 2;
    if let Some(places) = &places {
        places.set_visible(!searching);
    }
    let Some(section) = section else {
        return;
    };
    if !searching {
        section.set_visible(false);
        return;
    }
    let generation = state.search_gen.get();
    let folders = folders(&state.settings);
    let scanned = Arc::clone(&state.scanned.borrow());
    let state = state.clone();
    glib::spawn_future_local(async move {
        let spinner = big_gtk_kit::timer::OnceTimer::new();
        spinner.arm(SPINNER_DELAY, {
            let (state, section) = (state.clone(), section.downgrade());
            move || {
                if state.search_gen.get() == generation
                    && let Some(section) = section.upgrade()
                {
                    show_searching(&section);
                }
            }
        });
        let wanted = query_text.clone();
        let mut found = gio::spawn_blocking(move || {
            let daemon = socket().and_then(|socket| Daemon::find(&socket));
            search(daemon.as_ref(), &with_drives(folders), &wanted, &scanned)
        })
        .await
        .unwrap_or_default();
        spinner.cancel();
        if state.search_gen.get() != generation {
            return;
        }
        let local: std::collections::HashSet<String> =
            state.entries.borrow().iter().cloned().collect();
        let in_folder = state.folder.borrow().is_some();
        let listed = found.paths.len();
        found.paths.retain(|path| !local.contains(path));
        found.total -= listed - found.paths.len();
        fill(&state, &section, &found, in_folder);
    });
}

/// A spinner in place of the results until they come.
fn show_searching(section: &gtk::Box) {
    clear_box_children(section);
    let row = gtk::Box::builder()
        .spacing(8)
        .halign(gtk::Align::Center)
        .margin_top(12)
        .build();
    row.append(&adw::Spinner::new());
    row.append(
        &gtk::Label::builder()
            .label(i18n("Searching…"))
            .css_classes(["dimmed"])
            .build(),
    );
    section.append(&row);
    section.set_visible(true);
}

fn fill(state: &Rc<BrowserState>, section: &gtk::Box, found: &Found, in_folder: bool) {
    let hits = &found.paths;
    clear_box_children(section);
    if hits.is_empty() {
        // On the places page the answer is said; under a folder's own
        // matches an empty section would only repeat the folder's.
        section.set_visible(!in_folder);
        if !in_folder {
            section.append(
                &gtk::Label::builder()
                    .label(i18n("No video in your folders has that name"))
                    .css_classes(["dimmed"])
                    .margin_top(12)
                    .build(),
            );
        }
        return;
    }
    section.set_visible(true);
    let total = found.total.max(hits.len());
    let heading = if in_folder {
        ni18n(
            "{} more in your folders",
            "{} more in your folders",
            total as u64,
        )
    } else {
        ni18n("{} video found", "{} videos found", total as u64)
    }
    .replace("{}", &total.to_string());
    section.append(
        &gtk::Label::builder()
            .label(&heading)
            .xalign(0.0)
            .css_classes(["heading"])
            .margin_top(6)
            .build(),
    );
    if total > hits.len() {
        section.append(&sidebar_note(
            &i18n("Showing the first {}. Type more to narrow the search.")
                .replace("{}", &hits.len().to_string()),
        ));
    }
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    let names = Names::of(hits);
    for path in hits {
        list.append(&result_row(state, path, &names.name(path)));
    }
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(if in_folder { 240 } else { 520 })
        .child(&list)
        .build();
    section.append(&scroll);
}

/// A found video: its picture, name and folder. A click plays it right after
/// the current one; + adds it to the end of the playlist.
fn result_row(state: &Rc<BrowserState>, path: &str, name: &str) -> adw::ActionRow {
    let folder = big_media_engines::url::media_path(path)
        .parent()
        .map_or_default(|parent| abbreviate_home(&parent.to_string_lossy()));
    let row = adw::ActionRow::builder()
        .title(glib::markup_escape_text(name))
        .subtitle(glib::markup_escape_text(&folder))
        .subtitle_lines(1)
        .activatable(true)
        .build();
    let picture = gtk::Picture::builder()
        .content_fit(gtk::ContentFit::Cover)
        .build();
    let frame = gtk::Overlay::builder()
        .child(
            &gtk::Box::builder()
                .width_request(64)
                .height_request(36)
                .build(),
        )
        .valign(gtk::Align::Center)
        .overflow(gtk::Overflow::Hidden)
        .css_classes(["playlist-thumb-frame"])
        .build();
    frame.add_overlay(&picture);
    frame.set_measure_overlay(&picture, false);
    row.add_prefix(&frame);
    let add = tooltip::icon_button("list-add-symbolic", &i18n("Add to Playlist"), &["flat"]);
    add.set_valign(gtk::Align::Center);
    row.add_suffix(&add);
    {
        let state = state.clone();
        let path = path.to_string();
        big_gtk_kit::list::offer_activation(&row);
        row.connect_activated(move |_| {
            let _ = state.sender.output(VideoBrowserSidebarOutput::PlayNext {
                path: path.clone(),
                now: true,
            });
        });
    }
    {
        let state = state.clone();
        let path = path.to_string();
        add.connect_clicked(move |_| {
            let _ = state
                .sender
                .output(VideoBrowserSidebarOutput::Enqueue(vec![path.clone()]));
        });
    }
    let picture = picture.downgrade();
    let path = path.to_string();
    glib::spawn_future_local(async move {
        let texture = thumbnail::load_texture(path).await;
        if let (Some(texture), Some(picture)) = (texture, picture.upgrade()) {
            picture.set_paintable(Some(&texture));
        }
    });
    row
}

// Choosing the folders

/// The folders the library shows and searches: remove one, add one, or go
/// back to Videos, Downloads and the home folder.
pub(super) fn build_customize(state: &Rc<BrowserState>) {
    let page = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_start(8)
        .margin_end(8)
        .margin_bottom(8)
        .build();
    let top = gtk::Box::builder().spacing(6).build();
    let back = tooltip::icon_button("go-previous-symbolic", &i18n("Back"), &["flat", "circular"]);
    {
        let state = state.clone();
        back.connect_clicked(move |_| {
            state.customizing.set(false);
            state.rebuild();
        });
    }
    top.append(&back);
    top.append(
        &gtk::Label::builder()
            .label(i18n("Video Folders"))
            .css_classes(["heading"])
            .xalign(0.0)
            .hexpand(true)
            .build(),
    );
    page.append(&top);
    page.append(&sidebar_note(&i18n(
        "Their videos are listed and searched here. Folders BigSearch does not index are searched by the player, more slowly.",
    )));

    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    let chosen = folders(&state.settings);
    for dir in &chosen {
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&place_name(dir)))
            .subtitle(glib::markup_escape_text(dir))
            .subtitle_lines(1)
            .build();
        row.add_prefix(&gtk::Image::from_icon_name(place_icon(dir)));
        let remove = tooltip::icon_button("list-remove-symbolic", &i18n("Remove"), &["flat"]);
        remove.set_valign(gtk::Align::Center);
        remove.update_property(&[gtk::accessible::Property::Label(
            &i18n("Remove {}").replace("{}", &place_name(dir)),
        )]);
        // The last folder stays: a library of nothing would search nothing.
        remove.set_sensitive(chosen.len() > 1);
        {
            let state = state.clone();
            let dir = dir.clone();
            remove.connect_clicked(move |_| {
                let mut kept = folders(&state.settings);
                kept.retain(|kept| *kept != dir);
                save_folders(&state, &kept);
                state.rebuild();
            });
        }
        row.add_suffix(&remove);
        list.append(&row);
    }
    let add = adw::ActionRow::builder()
        .title(i18n("Add a Folder…"))
        .activatable(true)
        .build();
    add.add_prefix(&gtk::Image::from_icon_name("list-add-symbolic"));
    {
        let state = state.clone();
        big_gtk_kit::list::offer_activation(&add);
        add.connect_activated(move |_| {
            let Some(window) = state.window() else {
                return;
            };
            let state = state.clone();
            big_gtk_kit::file_dialog::present(
                Some(&window),
                big_gtk_kit::file_dialog::FileRequest::select_folder()
                    .titled(i18n("Add a Video Folder")),
                move |answer| {
                    let Some(folder) = big_gtk_kit::file_dialog::local_path(answer) else {
                        return;
                    };
                    let folder = big_media_engines::url::path_text(&folder).into_owned();
                    let mut kept = folders(&state.settings);
                    if !kept.contains(&folder) {
                        kept.push(folder);
                        save_folders(&state, &kept);
                    }
                    state.rebuild();
                },
            );
        });
    }
    list.append(&add);
    page.append(&list);

    let defaults = gtk::Button::builder()
        .label(i18n("Use the Standard Folders"))
        .tooltip_text(i18n("Videos, Downloads and the home folder"))
        .halign(gtk::Align::Start)
        .css_classes(["flat"])
        .sensitive(chosen != default_folders())
        .build();
    {
        let state = state.clone();
        defaults.connect_clicked(move |_| {
            save_folders(&state, &default_folders());
            state.rebuild();
        });
    }
    page.append(&defaults);

    if let Some(container) = state.container() {
        container.append(&scrolled(&page));
        // The rows are what a removed folder's focus belongs on, not the
        // panel's buttons above them.
        if state.refocus.take().is_some() {
            focus_first(list.upcast_ref());
        }
    }
}

/// `page` in the room the panel has left, scrolled when it needs more.
fn scrolled(page: &gtk::Box) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(page)
        .build()
}

/// A small dim note in the sidebar. Its natural width stays short of the
/// sidebar's, so it wraps inside instead of widening it.
fn sidebar_note(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .wrap(true)
        .max_width_chars(30)
        .xalign(0.0)
        .css_classes(["dimmed", "caption"])
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    /// A fake daemon answering each request in turn with `replies`; returns
    /// the requests it got.
    fn serve(socket: &Path, replies: Vec<String>) -> std::thread::JoinHandle<Vec<String>> {
        let listener = UnixListener::bind(socket).unwrap();
        std::thread::spawn(move || {
            let mut requests = Vec::new();
            for reply in replies {
                let (stream, _) = listener.accept().unwrap();
                let mut request = String::new();
                BufReader::new(stream.try_clone().unwrap())
                    .read_line(&mut request)
                    .unwrap();
                let mut writer = stream;
                writer.write_all(reply.as_bytes()).unwrap();
                writer.write_all(b"\n").unwrap();
                requests.push(request);
            }
            requests
        })
    }

    #[test]
    fn no_daemon_is_no_daemon() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Daemon::find(&dir.path().join("indexd.sock")).is_none());
    }

    #[test]
    fn search_asks_outer_folders_sniffs_ts() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("indexd.sock");
        // A transport stream syncs on 0x47 every 188 bytes; TypeScript does not.
        let stream = dir.path().join("recording.ts");
        let mut packets = vec![0_u8; 188 * 3];
        packets
            .iter_mut()
            .step_by(188)
            .for_each(|byte| *byte = 0x47);
        std::fs::write(&stream, packets).unwrap();
        let code = dir.path().join("prompt.ts");
        std::fs::write(&code, "export const x = 1;\n").unwrap();
        let server = serve(
            &socket,
            vec![
                r#"{"kind":"status","v":2,"capabilities":["sources","list-filtered"]}"#.into(),
                r#"{"kind":"sources","v":2,"roots":[{"path":"/home/u"}]}"#.into(),
                concat!(
                    r#"{"kind":"query","v":2,"total":5,"hits":["#,
                    r#"{"path":"/home/u/Videos/show.mkv","available":true},"#,
                    r#"{"path":"/home/u/Videos/offline.mp4","available":false},"#,
                    r#"{"path":"relative.mp4","available":true},"#,
                    r#"{"path":"/home/u/Videos/notes.txt","available":true}"#,
                    r#"]}"#,
                )
                .into(),
                format!(
                    r#"{{"kind":"query","v":2,"total":2,"hits":[{{"path":{:?},"available":true}},{{"path":{:?},"available":true}}]}}"#,
                    code.to_str().unwrap(),
                    stream.to_str().unwrap(),
                ),
            ],
        );
        let daemon = Daemon::find(&socket).unwrap();
        assert!(daemon.lists);
        assert!(daemon.indexes("/home/u/Videos"));
        assert!(!daemon.indexes("/run/media/u/disk"));
        // Videos is inside the home folder: asked once, as part of it.
        let found = search(
            Some(&daemon),
            &["/home/u/Videos".to_string(), "/home/u".to_string()],
            "show",
            &Mutex::default(),
        );
        let requests: Vec<serde_json::Value> = server
            .join()
            .unwrap()
            .iter()
            .map(|request| serde_json::from_str(request).unwrap())
            .collect();
        assert_eq!(requests.len(), 4);
        assert_eq!(requests[2]["q"], "show");
        assert_eq!(requests[2]["mode"], "name");
        assert_eq!(requests[2]["filter"]["under"], "/home/u");
        let asked = requests[2]["filter"]["ext"].as_array().unwrap();
        assert!(asked.contains(&"mkv".into()) && !asked.contains(&"ts".into()));
        assert_eq!(requests[3]["filter"]["ext"], serde_json::json!(["ts"]));
        assert_eq!(
            found.paths,
            ["/home/u/Videos/show.mkv", stream.to_str().unwrap()]
        );
        assert_eq!(found.total, 6);
    }

    #[test]
    fn typed_daemon_gets_one_query() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("indexd.sock");
        let server = serve(
            &socket,
            vec![
                r#"{"kind":"status","v":2,"capabilities":["sources","list-filtered","mime-filter"]}"#.into(),
                r#"{"kind":"sources","v":2,"roots":[{"path":"/home/u"}]}"#.into(),
                concat!(
                    r#"{"kind":"query","v":2,"total":3,"hits":["#,
                    r#"{"path":"/home/u/recording","available":true,"mime":"video/mp2t"},"#,
                    r#"{"path":"/home/u/clip.ts","available":true,"mime":"video/mp2t"},"#,
                    r#"{"path":"/home/u/away.mkv","available":false,"mime":"video/matroska"}"#,
                    r#"]}"#,
                )
                .into(),
            ],
        );
        let daemon = Daemon::find(&socket).unwrap();
        assert!(daemon.types);
        let found = search(
            Some(&daemon),
            &["/home/u".to_string()],
            "re",
            &Mutex::default(),
        );
        let requests: Vec<serde_json::Value> = server
            .join()
            .unwrap()
            .iter()
            .map(|request| serde_json::from_str(request).unwrap())
            .collect();
        assert_eq!(requests.len(), 3);
        assert_eq!(
            requests[2]["filter"],
            serde_json::json!({ "mime": ["video/*"], "under": "/home/u" })
        );
        assert_eq!(found.paths, ["/home/u/recording", "/home/u/clip.ts"]);
        assert_eq!(found.total, 3);
    }

    #[test]
    fn unanswered_folder_is_scanned() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Holiday Trip.mp4"), b"").unwrap();
        let folder = dir.path().to_string_lossy().into_owned();
        let socket = dir.path().join("indexd.sock");
        let server = serve(
            &socket,
            vec![
                r#"{"kind":"status","v":2,"capabilities":["sources","mime-filter"]}"#.into(),
                format!(r#"{{"kind":"sources","v":2,"roots":[{{"path":{folder:?}}}]}}"#),
                "not an answer".into(),
            ],
        );
        let daemon = Daemon::find(&socket).unwrap();
        let found = search(Some(&daemon), &[folder], "holiday", &Mutex::default());
        assert_eq!(server.join().unwrap().len(), 3);
        assert_eq!((found.total, found.paths.len()), (1, 1));
    }

    #[test]
    fn unindexed_folder_is_scanned() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Holiday Trip.mp4"), b"").unwrap();
        std::fs::write(dir.path().join("notes.txt"), b"").unwrap();
        let folder = dir.path().to_string_lossy().into_owned();
        let found = search(None, &[folder], "holiday", &Mutex::default());
        assert_eq!(found.total, 1);
        assert_eq!(found.paths.len(), 1, "{:?}", found.paths);
        assert!(found.paths[0].ends_with("Holiday Trip.mp4"));
    }

    /// A scan answers the keys typed after it, and not a search made later.
    #[test]
    fn old_scan_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Old Name.mp4"), b"").unwrap();
        let folders = [dir.path().to_string_lossy().into_owned()];
        let scanned = Mutex::new(Scans::new());
        let hits = || search(None, &folders, "name", &scanned).total;
        assert_eq!(hits(), 1);
        std::fs::write(dir.path().join("New Name.mp4"), b"").unwrap();
        assert_eq!(hits(), 1);
        for (read, _) in scanned.lock().unwrap().values_mut() {
            *read = read.checked_sub(SCAN_KEPT).unwrap();
        }
        assert_eq!(hits(), 2);
    }

    /// The folder holds no video: only the scan under way knows one.
    #[test]
    fn search_waits_for_running_scan() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().to_string_lossy().into_owned();
        let scanned = Mutex::new(Scans::new());
        std::thread::scope(|scope| {
            let mut running = scanned.lock().unwrap();
            let typed =
                scope.spawn(|| search(None, std::slice::from_ref(&folder), "trip", &scanned).total);
            std::thread::sleep(Duration::from_millis(50));
            assert!(!typed.is_finished());
            let found = vec![format!("{folder}/Trip.mp4")];
            running.insert(folder.clone(), (Instant::now(), found));
            drop(running);
            assert_eq!(typed.join().unwrap(), 1);
        });
    }

    #[test]
    fn under_means_inside() {
        assert!(is_under("/home/u/Videos/a.mp4", "/home/u/Videos"));
        assert!(is_under("/home/u/Videos/a.mp4", "/home/u/Videos/"));
        assert!(!is_under("/home/u/Videos2/a.mp4", "/home/u/Videos"));
    }
}
