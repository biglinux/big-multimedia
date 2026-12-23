// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! File drag-and-drop helpers for app widgets.

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use relm4::gtk;
use std::path::PathBuf;

/// Parse a `text/uri-list` payload into one entry per line.
///
/// Strips blank lines and `#`-prefixed comments per RFC 2483. `max_items`
/// caps the resulting vector; `None` means unbounded. Callers typically
/// feed the result into [`drop_paths_from_text`] to resolve `file://` URIs.
fn parse_uri_list(text: &str, max_items: Option<usize>) -> Vec<String> {
    let limit = max_items.unwrap_or(usize::MAX);
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .take(limit)
        .map(ToOwned::to_owned)
        .collect()
}

/// Resolve a `text/uri-list` drop payload to local filesystem paths.
///
/// Each entry is parsed by [`parse_uri_list`] and kept when
/// [`big_media_engines::url::local_path`] reads it as a path on this computer.
fn drop_paths_from_text(text: &str, max_items: Option<usize>) -> Vec<PathBuf> {
    parse_uri_list(text, max_items)
        .into_iter()
        .filter_map(|entry| big_media_engines::url::local_path(&entry))
        .collect()
}

/// Extract dropped paths from a `gtk::DropTarget` signal value.
///
/// Recognizes [`gio::File`], [`gdk::FileList`], and plain `String`
/// (treated as a uri-list). Returns an empty vector when the value carries
/// no recognized type.
fn drop_paths_from_value(value: &glib::Value) -> Vec<PathBuf> {
    if let Ok(file) = value.get::<gio::File>() {
        return file.path().into_iter().collect();
    }
    if let Ok(list) = value.get::<gdk::FileList>() {
        return list
            .files()
            .into_iter()
            .filter_map(|file| file.path())
            .collect();
    }
    if let Ok(text) = value.get::<String>() {
        return drop_paths_from_text(&text, None);
    }
    Vec::new()
}

/// Build a [`gtk::DropTarget`] that accepts file/path payloads.
///
/// The returned target reports the supplied [`gdk::DragAction`] and recognizes
/// `gdk::FileList`, `gio::File`, and plain string drops. Pair with
/// [`drop_text_paths`] to read the paths from the drop signal.
pub fn path_drop_target(action: gdk::DragAction) -> gtk::DropTarget {
    let drop_target = gtk::DropTarget::builder().actions(action).build();
    // GTK hands over the first of these the source offers, and a `gio::File`
    // holds only the first of several files.
    drop_target.set_types(&[
        gdk::FileList::static_type(),
        gio::File::static_type(),
        String::static_type(),
    ]);
    drop_target
}

/// The dropped files as text, the form the players open
/// ([`big_media_engines::url::path_text`]): `None` for a drop with no file.
#[must_use]
pub fn drop_text_paths(value: &glib::Value) -> Option<Vec<String>> {
    let paths = drop_paths_from_value(value);
    if paths.is_empty() {
        return None;
    }
    Some(
        paths
            .into_iter()
            .map(|path| {
                big_media_engines::url::path_text(&recover_replaced_names(path)).into_owned()
            })
            .collect(),
    )
}

/// The file `path` names when its source (Qt's Dolphin) wrote U+FFFD for name
/// bytes in an older encoding: each such name becomes the one entry of its
/// folder that reads the same, and `path` stays as it is when that is not one.
fn recover_replaced_names(path: PathBuf) -> PathBuf {
    // Only text Dolphin wrote holds U+FFFD; bytes that are not UTF-8 came
    // from the file's own name.
    let replaced =
        |name: &std::ffi::OsStr| name.to_str().is_some_and(|name| name.contains('\u{fffd}'));
    if !replaced(path.as_os_str()) || path.exists() {
        return path;
    }
    let mut found = PathBuf::new();
    for component in path.components() {
        let name = component.as_os_str();
        if replaced(name) && !found.join(name).exists() {
            let shown = name.to_string_lossy();
            let mut matches = std::fs::read_dir(&found)
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| entry.file_name())
                .filter(|entry| entry.to_string_lossy() == shown);
            match (matches.next(), matches.next()) {
                (Some(entry), None) => found.push(entry),
                _ => return path,
            }
        } else {
            found.push(name);
        }
    }
    found
}

/// Attach a copy-action drop target to `widget` that forwards the dropped
/// paths as [`drop_text_paths`] reads them, refusing a drop it cannot read.
///
/// The callback returns `true` to accept the drop, `false` to refuse it.
///
/// # Examples
///
/// ```no_run
/// use big_media_app::widgets::add_file_drop_target;
/// use gtk::prelude::*;
///
/// gtk::init().unwrap();
/// let label = gtk::Label::new(Some("Drop files here"));
/// add_file_drop_target(&label, |paths| {
///     println!("got {} paths", paths.len());
///     true
/// });
/// ```
pub fn add_file_drop_target<W, F>(widget: &W, on_paths: F)
where
    W: IsA<gtk::Widget>,
    F: Fn(Vec<String>) -> bool + 'static,
{
    let drop_target = path_drop_target(gdk::DragAction::COPY);
    drop_target.connect_drop(move |_, value, _, _| drop_text_paths(value).is_some_and(&on_paths));
    widget.add_controller(drop_target);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk::glib::value::ToValue;

    #[test]
    fn uri_list_parser_ignores_comments_and_limits() {
        assert_eq!(
            parse_uri_list("# comment\nfile:///a\n\nfile:///b\nfile:///c", Some(2)),
            vec!["file:///a".to_string(), "file:///b".to_string()]
        );
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn text_drop_accepts_uris_and_paths() {
        assert_eq!(
            drop_paths_from_text("file:///tmp/a.mp3\n/home/me/b.mp3", None),
            vec![
                std::path::PathBuf::from("/tmp/a.mp3"),
                std::path::PathBuf::from("/home/me/b.mp3")
            ]
        );
    }

    /// Guards: regression: Dolphin drags a name in an older encoding with U+FFFD
    /// in place of its bytes, which names no file.
    #[test]
    #[cfg_attr(miri, ignore)]
    fn replaced_name_finds_its_file() {
        use std::os::unix::ffi::OsStrExt as _;
        let dir = tempfile::tempdir().unwrap();
        let album = dir
            .path()
            .join(std::ffi::OsStr::from_bytes(b"Batalh\xe4es"));
        std::fs::create_dir(&album).unwrap();
        std::fs::write(album.join("1.mp3"), b"").unwrap();
        let dragged = dir.path().join("Batalh\u{fffd}es/1.mp3");
        assert_eq!(recover_replaced_names(dragged.clone()), album.join("1.mp3"));

        // Two names that read the same: neither is guessed.
        std::fs::create_dir(
            dir.path()
                .join(std::ffi::OsStr::from_bytes(b"Batalh\xf5es")),
        )
        .unwrap();
        assert_eq!(recover_replaced_names(dragged.clone()), dragged);

        // A missing name that is not UTF-8 is the file's own, not a stand-in.
        let missing = album.join(std::ffi::OsStr::from_bytes(b"b\xff.mp3"));
        std::fs::write(album.join(std::ffi::OsStr::from_bytes(b"b\xfe.mp3")), b"").unwrap();
        assert_eq!(recover_replaced_names(missing.clone()), missing);
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn text_drop_keeps_older_encoding() {
        assert_eq!(
            drop_text_paths(&"file:///tmp/a.mp3\nfile:///tmp/b%FF.mp3".to_value()),
            Some(vec![
                "/tmp/a.mp3".to_string(),
                "file:///tmp/b%FF.mp3".to_string()
            ])
        );
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn drop_paths_from_value_accepts_string_payload() {
        let dropped_value = "/tmp/a.mp3\n/tmp/b.mp3".to_value();

        assert_eq!(
            drop_paths_from_value(&dropped_value),
            vec![
                std::path::PathBuf::from("/tmp/a.mp3"),
                std::path::PathBuf::from("/tmp/b.mp3")
            ]
        );
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn several_dropped_files_all_arrive() {
        gtk::init().expect("isolated GTK session");
        let offered = gdk::ContentFormatsBuilder::new()
            .add_type(gio::File::static_type())
            .add_type(gdk::FileList::static_type())
            .build();
        let target = path_drop_target(gdk::DragAction::COPY);
        let accepted = target.formats().expect("the target's types");
        assert_eq!(accepted.match_type(&offered), gdk::FileList::static_type());
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn value_drop_accepts_gio_file() {
        let file = gio::File::for_path("/tmp/a.mp3");
        let dropped_value = file.to_value();

        assert_eq!(
            drop_paths_from_value(&dropped_value),
            vec![std::path::PathBuf::from("/tmp/a.mp3")]
        );
    }
}
