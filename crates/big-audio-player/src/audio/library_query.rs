//! Pure (GTK-free) library node → track resolution for the Relm4 `AudioShell`.
//!
//! The shell runs these off the read-only DB connection and queues the tracks
//! of an activated node.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::audio::browser_node::BrowserNodeKind;
use crate::audio::library_grouping::{GroupBy, LibraryGrouping};
use crate::audio::ui::library_tree::{LibraryTreeNode, LibraryTreeSelection, LibraryTreeSnapshot};
use crate::db::models::Track;
use crate::db::queries;
use crate::db::queries_advanced::ANY_ARTIST;
use crate::i18n::i18n;
use big_media_components::playlist_order::natural_cmp;

/// Resolve the chosen library nodes into their tracks, in order. A song under
/// several of them, such as an album chosen with its artist, comes once.
pub(crate) fn query_tracks_for_nodes(
    conn: &rusqlite::Connection,
    nodes: &[LibraryTreeSelection],
    filter_text: &str,
    age_secs: Option<i64>,
    grouping: &LibraryGrouping,
) -> big_media_runtime::Result<Vec<Track>> {
    let mut seen = HashSet::new();
    let mut tracks = Vec::new();
    for node in nodes {
        let found = query_tracks_for_node(
            conn,
            node.kind,
            &node.key,
            &node.secondary,
            filter_text,
            age_secs,
            grouping,
        )?;
        tracks.extend(found.into_iter().filter(|track| seen.insert(track.id)));
    }
    Ok(tracks)
}

/// Resolve a selected library node into its tracks (in DB order).
fn query_tracks_for_node(
    conn: &rusqlite::Connection,
    node_kind: BrowserNodeKind,
    node_key: &str,
    node_secondary: &str,
    filter_text: &str,
    age_secs: Option<i64>,
    grouping: &LibraryGrouping,
) -> big_media_runtime::Result<Vec<Track>> {
    match node_kind {
        BrowserNodeKind::All => queries::get_library_tracks(conn, &[], filter_text, age_secs),
        BrowserNodeKind::VariousArtists => {
            let tracks = queries::get_library_tracks(conn, &[], filter_text, age_secs)?;
            let compilations = compilations(&tracks).into_iter();
            Ok(compilations.flat_map(|(_, songs)| songs).cloned().collect())
        }
        // An artist's own album may have the title of a compilation.
        BrowserNodeKind::Album if node_secondary == i18n("Various Artists") => {
            let album = [("album", node_key)];
            let tracks = queries::get_library_tracks(conn, &album, filter_text, age_secs)?;
            let compilations = compilations(&tracks).into_iter();
            Ok(compilations.flat_map(|(_, songs)| songs).cloned().collect())
        }
        BrowserNodeKind::Divider | BrowserNodeKind::Station | BrowserNodeKind::Folder => {
            Ok(Vec::new())
        }
        BrowserNodeKind::File => Ok(Vec::from_iter(queries::get_track_by_path(conn, node_key)?)),
        BrowserNodeKind::Artist
        | BrowserNodeKind::Album
        | BrowserNodeKind::Genre
        | BrowserNodeKind::Year
        | BrowserNodeKind::Format
        | BrowserNodeKind::Playlist
        | BrowserNodeKind::SmartPlaylist => {
            let mut filters: Vec<(&str, &str)> = node_secondary
                .split(PARENT_FILTER_SEPARATOR)
                .filter_map(|filter| filter.split_once(':'))
                .collect();
            // One filter per ancestor, so their count is the node's own level.
            let group_by = match node_kind {
                BrowserNodeKind::Artist
                    if grouping.level(filters.len()) == GroupBy::AlbumArtist =>
                {
                    GroupBy::AlbumArtist
                }
                BrowserNodeKind::Album => GroupBy::Album,
                BrowserNodeKind::Genre => GroupBy::Genre,
                BrowserNodeKind::Year => GroupBy::Year,
                BrowserNodeKind::Format => GroupBy::Format,
                _ => GroupBy::Artist,
            };
            filters.push((group_by.column(), node_key));
            // The rows either tag names, then those grouped under it.
            let mut artist = None;
            for filter in &mut filters {
                if filter.0 == GroupBy::Artist.column() {
                    artist = Some(filter.1);
                    filter.0 = ANY_ARTIST;
                }
            }
            let mut tracks = queries::get_library_tracks(conn, &filters, filter_text, age_secs)?;
            if let Some(artist) = artist {
                let various = various_artists_names();
                tracks.retain(|track| browsing_artist(track, &various) == artist);
            }
            Ok(tracks)
        }
    }
}

/// Joins the `column:value` filters of a group node's ancestors in its
/// `secondary`: the ASCII unit separator, which tag text does not use.
const PARENT_FILTER_SEPARATOR: char = '\u{1f}';

/// What tags name the artist of a compilation, in lower case.
fn various_artists_names() -> [String; 5] {
    let translated = i18n("Various Artists").to_lowercase();
    ["various artists", "various", "va", "v.a.", &translated].map(str::to_owned)
}

fn is_various(name: &str, various: &[String]) -> bool {
    various.contains(&name.trim().to_lowercase())
}

/// The artist a song is found under: its album's, so a song with a guest stays
/// with the rest of the album. A compilation has none, and its songs keep theirs.
fn browsing_artist<'a>(track: &'a Track, various: &[String]) -> &'a str {
    track
        .album_artist
        .as_deref()
        .filter(|name| !name.trim().is_empty() && !is_various(name, various))
        .or(track.artist.as_deref())
        .unwrap_or_default()
}

/// The albums of several artists among `tracks`, by title, each with its songs
/// in their incoming order: those whose album artist says so, and those of one
/// folder that name several artists and no album artist. A title two artists
/// share is not one.
fn compilations(tracks: &[Track]) -> Vec<(&str, Vec<&Track>)> {
    let various = various_artists_names();
    fn album_artist(track: &Track) -> &str {
        track.album_artist.as_deref().unwrap_or_default().trim()
    }
    let mut albums: HashMap<&str, Vec<&Track>> = HashMap::new();
    for track in tracks {
        if let Some(album) = track.album.as_deref().filter(|album| !album.is_empty()) {
            albums.entry(album).or_default().push(track);
        }
    }
    let mut compilations: Vec<_> = albums
        .into_iter()
        .filter_map(|(album, mut songs)| {
            let mut artists: HashMap<Option<&Path>, HashSet<&str>> = HashMap::new();
            for song in songs.iter().filter(|song| album_artist(song).is_empty()) {
                let artists = artists
                    .entry(Path::new(&song.file_path).parent())
                    .or_default();
                artists.extend(song.artist.as_deref().filter(|artist| !artist.is_empty()));
            }
            songs.retain(|song| {
                let name = album_artist(song);
                is_various(name, &various)
                    || name.is_empty() && artists[&Path::new(&song.file_path).parent()].len() > 1
            });
            (!songs.is_empty()).then_some((album, songs))
        })
        .collect();
    compilations.sort_by(|(a, _), (b, _)| natural_cmp(a, b));
    compilations
}

/// Build the full nested library tree (the `SetLibraryTree` payload) from the
/// group + recursive child queries: the producer side of the atomic preload.
pub(crate) fn try_build_library_tree_snapshot(
    conn: &rusqlite::Connection,
    grouping: &LibraryGrouping,
    filter: &str,
    age_secs: Option<i64>,
) -> Result<LibraryTreeSnapshot, &'static str> {
    let total = queries::get_library_track_count(conn, filter, age_secs)
        .map_err(|_| "library count failed")?;
    if total == 0 {
        return Ok(LibraryTreeSnapshot::default());
    }

    let level0 = grouping.level(0);
    if level0 == GroupBy::None {
        // Songs view: flat file leaves, no grouping.
        let tracks = queries::get_library_tracks(conn, &[], filter, age_secs)
            .map_err(|_| "library query failed")?;
        return Ok(LibraryTreeSnapshot {
            level0: tracks.iter().map(file_node).collect(),
        });
    }

    let mut level0_nodes = vec![LibraryTreeNode {
        kind: BrowserNodeKind::All,
        label: i18n("All Tracks"),
        key: String::new(),
        count: total as i32,
        secondary: String::new(),
        children: Vec::new(),
        track: None,
    }];

    // One query for every matching track, grouped here. A query per group
    // scans the whole table each time, since COALESCE keeps the column
    // indexes out.
    // `get_library_tracks` returns the leaf order, and grouping keeps it.
    let tracks = queries::get_library_tracks(conn, &[], filter, age_secs)
        .map_err(|_| "library query failed")?;

    // "Various Artists" bucket (compilations), only under an artist top level.
    let compilations = if matches!(level0, GroupBy::Artist | GroupBy::AlbumArtist) {
        compilations(&tracks)
    } else {
        Vec::new()
    };
    if !compilations.is_empty() {
        let va_count: usize = compilations.iter().map(|(_, songs)| songs.len()).sum();
        let va_children = compilations
            .iter()
            .map(|(album, songs)| LibraryTreeNode {
                kind: BrowserNodeKind::Album,
                label: (*album).to_owned(),
                key: (*album).to_owned(),
                count: songs.len() as i32,
                secondary: i18n("Various Artists"),
                children: songs.iter().copied().map(file_node).collect(),
                track: None,
            })
            .collect();
        level0_nodes.push(LibraryTreeNode {
            kind: BrowserNodeKind::VariousArtists,
            label: i18n("Various Artists"),
            key: "__various_artists__".to_string(),
            count: va_count as i32,
            secondary: String::new(),
            children: va_children,
            track: None,
        });
    }

    let all: Vec<&Track> = tracks.iter().collect();
    level0_nodes.extend(group_nodes(grouping, 0, &all, ""));
    Ok(LibraryTreeSnapshot {
        level0: level0_nodes,
    })
}

/// The text a track groups under for `group_by`, as the SQL grouping spells it:
/// `COALESCE(column, '')`, with the integer columns cast to text. An artist is
/// the [`browsing_artist`].
fn group_value(track: &Track, group_by: GroupBy, various: &[String]) -> String {
    let text = |value: &Option<String>| value.clone().unwrap_or_default();
    let number = |value: Option<i32>| value.map_or_default(|n| n.to_string());
    match group_by {
        GroupBy::None => String::new(),
        GroupBy::Artist => browsing_artist(track, various).to_owned(),
        GroupBy::AlbumArtist => text(&track.album_artist),
        GroupBy::Album => text(&track.album),
        GroupBy::Genre => text(&track.genre),
        GroupBy::Year => number(track.year),
        GroupBy::Format => text(&track.format),
    }
}

/// The group nodes of `tracks` at `level_idx`: distinct values in
/// [`natural_cmp`], the songs without one in a last group, each counting all
/// of its tracks. Past the last level
/// the tracks become file leaves in their incoming order. `parent_filters`
/// are the ancestors' filters, which each node carries in its `secondary`.
fn group_nodes(
    grouping: &LibraryGrouping,
    level_idx: usize,
    tracks: &[&Track],
    parent_filters: &str,
) -> Vec<LibraryTreeNode> {
    let group_by = grouping.level(level_idx);
    let various = various_artists_names();
    let mut groups: HashMap<String, Vec<&Track>> = HashMap::new();
    for track in tracks {
        groups
            .entry(group_value(track, group_by, &various))
            .or_default()
            .push(track);
    }
    let mut groups: Vec<(String, Vec<&Track>)> = groups.into_iter().collect();
    groups.sort_by(|(a, _), (b, _)| {
        let last = a.is_empty().cmp(&b.is_empty());
        last.then_with(|| natural_cmp(a, b))
    });
    let next_idx = level_idx + 1;
    let kind = group_by.node_kind();
    groups
        .into_iter()
        .map(|(value, members)| {
            let children = if next_idx >= grouping.depth() {
                members.iter().map(|track| file_node(track)).collect()
            } else {
                let filter = format!("{}:{value}", group_by.column());
                let filters = if parent_filters.is_empty() {
                    filter
                } else {
                    format!("{parent_filters}{PARENT_FILTER_SEPARATOR}{filter}")
                };
                group_nodes(grouping, next_idx, &members, &filters)
            };
            LibraryTreeNode {
                kind,
                count: members.len() as i32,
                children,
                label: if value.is_empty() {
                    group_by.unknown_name()
                } else {
                    value.clone()
                },
                key: value,
                secondary: parent_filters.to_owned(),
                track: None,
            }
        })
        .collect()
}

/// A file-leaf node carrying the full track (drag/export) + the tab-joined
/// metadata the tree row shows (`album\tduration\tartist\thash`).
fn file_node(track: &Track) -> LibraryTreeNode {
    let secondary = format!(
        "{}\t{}\t{}\t{}",
        track.display_album(),
        big_media_components::time::playback_time(track.duration_secs),
        track.display_artist(),
        track.art_hash.as_deref().unwrap_or(""),
    );
    LibraryTreeNode {
        kind: BrowserNodeKind::File,
        label: track.display_title().to_string(),
        key: track.file_path.clone(),
        count: 0,
        secondary,
        children: Vec::new(),
        track: Some(track.clone()),
    }
}

#[cfg(test)]
fn build_library_tree_snapshot(
    conn: &rusqlite::Connection,
    grouping: &LibraryGrouping,
    filter: &str,
    age: Option<i64>,
) -> LibraryTreeSnapshot {
    try_build_library_tree_snapshot(conn, grouping, filter, age).expect("valid test fixture")
}

#[cfg(test)]
#[cfg(not(miri))]
mod tests {
    use super::*;
    use crate::db::queries::insert_track;
    use crate::db::schema;
    use big_media_runtime::Result as MediaResult;
    use rusqlite::Connection;

    fn setup_db() -> MediaResult<Connection> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        schema::run_migrations(&conn)?;
        Ok(conn)
    }

    fn track(
        path: &str,
        artist: &str,
        album_artist: &str,
        album: &str,
        genre: &str,
        year: i32,
    ) -> Track {
        Track {
            id: 0,
            file_path: path.to_string(),
            title: Some(format!("title {path}")),
            artist: Some(artist.to_string()),
            album: Some(album.to_string()),
            album_artist: Some(album_artist.to_string()),
            track_number: Some(1),
            disc_number: None,
            year: Some(year),
            genre: Some(genre.to_string()),
            duration_secs: 100.0,
            file_size: None,
            bitrate: None,
            sample_rate: None,
            channels: None,
            format: Some("MP3".into()),
            art_hash: None,
            date_added: 0,
            last_played: None,
            play_count: 0,
            rating: 0,
            modified_at: None,
        }
    }

    /// Two "Debut" tracks by Alice, one "Solo" by Bob, and a two-artist
    /// "Comp" compilation (Carol + Dave under album_artist "VA").
    fn seed_library(conn: &Connection) -> MediaResult<()> {
        insert_track(
            conn,
            &track("/m/a1.mp3", "Alice", "Alice", "Debut", "Rock", 2000),
        )?;
        insert_track(
            conn,
            &track("/m/a2.mp3", "Alice", "Alice", "Debut", "Rock", 2000),
        )?;
        insert_track(
            conn,
            &track("/m/b1.flac", "Bob", "Bob", "Solo", "Jazz", 2010),
        )?;
        insert_track(
            conn,
            &track("/m/c1.mp3", "Carol", "VA", "Comp", "Pop", 2020),
        )?;
        insert_track(conn, &track("/m/c2.mp3", "Dave", "VA", "Comp", "Pop", 2020))?;
        Ok(())
    }

    fn artist_grouping() -> LibraryGrouping {
        LibraryGrouping {
            levels: [GroupBy::Artist, GroupBy::None, GroupBy::None],
        }
    }

    #[test]
    fn chosen_nodes_give_each_song_once() -> MediaResult<()> {
        let conn = setup_db()?;
        seed_library(&conn)?;
        let node = |kind, key: &str| LibraryTreeSelection {
            kind,
            key: key.to_owned(),
            secondary: String::new(),
        };
        let chosen = [
            node(BrowserNodeKind::File, "/m/b1.flac"),
            node(BrowserNodeKind::File, "/m/a2.mp3"),
            node(BrowserNodeKind::Artist, "Alice"),
        ];
        let tracks = query_tracks_for_nodes(&conn, &chosen, "", None, &artist_grouping())?;
        let paths: Vec<_> = tracks.iter().map(|t| t.file_path.as_str()).collect();
        assert_eq!(paths, ["/m/b1.flac", "/m/a2.mp3", "/m/a1.mp3"]);
        Ok(())
    }

    #[test]
    fn query_all_returns_every_track() -> MediaResult<()> {
        let conn = setup_db()?;
        seed_library(&conn)?;
        let tracks = query_tracks_for_node(
            &conn,
            BrowserNodeKind::All,
            "",
            "",
            "",
            None,
            &artist_grouping(),
        )?;
        assert_eq!(tracks.len(), 5);
        Ok(())
    }

    #[test]
    fn file_node_resolves_one_track() -> MediaResult<()> {
        let conn = setup_db()?;
        seed_library(&conn)?;
        let found = query_tracks_for_node(
            &conn,
            BrowserNodeKind::File,
            "/m/b1.flac",
            "",
            "",
            None,
            &artist_grouping(),
        )?;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].file_path, "/m/b1.flac");

        let missing = query_tracks_for_node(
            &conn,
            BrowserNodeKind::File,
            "/m/nope.flac",
            "",
            "",
            None,
            &artist_grouping(),
        )?;
        assert_eq!(missing, Vec::<Track>::new());
        Ok(())
    }

    #[test]
    fn unreadable_library_node_errors() -> MediaResult<()> {
        let conn = Connection::open_in_memory()?;
        for kind in [
            BrowserNodeKind::All,
            BrowserNodeKind::VariousArtists,
            BrowserNodeKind::File,
            BrowserNodeKind::Artist,
            BrowserNodeKind::Album,
        ] {
            let result =
                query_tracks_for_node(&conn, kind, "key", "", "", None, &artist_grouping());
            assert!(result.is_err(), "{kind:?} resolved {result:?}");
        }
        Ok(())
    }

    #[test]
    fn query_non_track_nodes_are_empty() -> MediaResult<()> {
        let conn = setup_db()?;
        seed_library(&conn)?;
        for kind in [
            BrowserNodeKind::Divider,
            BrowserNodeKind::Station,
            BrowserNodeKind::Folder,
        ] {
            let tracks =
                query_tracks_for_node(&conn, kind, "anything", "", "", None, &artist_grouping())?;
            assert!(tracks.is_empty(), "{kind:?} should resolve to no tracks");
        }
        Ok(())
    }

    #[test]
    fn album_genre_year_filter_by_column() -> MediaResult<()> {
        let conn = setup_db()?;
        seed_library(&conn)?;
        let g = artist_grouping();

        let album =
            query_tracks_for_node(&conn, BrowserNodeKind::Album, "Debut", "", "", None, &g)?;
        assert_eq!(album.len(), 2);

        let genre = query_tracks_for_node(&conn, BrowserNodeKind::Genre, "Jazz", "", "", None, &g)?;
        assert_eq!(genre.len(), 1);
        assert_eq!(genre[0].file_path, "/m/b1.flac");

        // `year` is an INTEGER column; the node key arrives as text. This
        // exercises the `Year` column arm end-to-end (regression for the
        // int-vs-text affinity fix in big-media-data).
        let year = query_tracks_for_node(&conn, BrowserNodeKind::Year, "2020", "", "", None, &g)?;
        assert_eq!(year.len(), 2);
        let none = query_tracks_for_node(&conn, BrowserNodeKind::Year, "1999", "", "", None, &g)?;
        assert_eq!(none, Vec::<Track>::new());
        Ok(())
    }

    #[test]
    fn guest_songs_stay_with_the_album() -> MediaResult<()> {
        let conn = setup_db()?;
        for (path, artist, album_artist) in [
            ("/1", "Ana", "Ana"),
            ("/2", "Ana feat. Bia", "Ana"),
            ("/3", "Ana", ""),
            ("/4", "Bia", "Various Artists"),
        ] {
            insert_track(&conn, &track(path, artist, album_artist, path, "", 2000))?;
        }
        let grouping = LibraryGrouping::artist_album();
        let tree = build_library_tree_snapshot(&conn, &grouping, "", None);
        let groups: Vec<_> = tree.level0[2..]
            .iter()
            .map(|node| (node.key.as_str(), node.count))
            .collect();
        assert_eq!(groups, [("Ana", 3), ("Bia", 1)]);
        for (path, songs) in [
            (&["Ana"][..], &["/1", "/2", "/3"][..]),
            (&["Ana", "/2"], &["/2"]),
            (&["Bia"], &["/4"]),
        ] {
            let node = tree_node(&tree.level0, path);
            let (kind, key, parents) = (node.kind, &node.key, &node.secondary);
            let tracks = query_tracks_for_node(&conn, kind, key, parents, "", None, &grouping)?;
            let mut found: Vec<_> = tracks.iter().map(|track| &track.file_path).collect();
            found.sort_unstable();
            assert_eq!(found, songs, "{path:?}");
        }
        Ok(())
    }

    #[test]
    fn artist_grouping_uses_artist_column() -> MediaResult<()> {
        let conn = setup_db()?;
        seed_library(&conn)?;
        // "VA" names a compilation, whose songs stay with their own artists.
        let by_artist = query_tracks_for_node(
            &conn,
            BrowserNodeKind::Artist,
            "Alice",
            "",
            "",
            None,
            &artist_grouping(),
        )?;
        assert_eq!(by_artist.len(), 2);
        let va = query_tracks_for_node(
            &conn,
            BrowserNodeKind::Artist,
            "VA",
            "",
            "",
            None,
            &artist_grouping(),
        )?;
        assert_eq!(va, Vec::<Track>::new());
        Ok(())
    }

    #[test]
    fn album_artist_grouping_uses_its_column() -> MediaResult<()> {
        let conn = setup_db()?;
        seed_library(&conn)?;
        let g = LibraryGrouping {
            levels: [GroupBy::AlbumArtist, GroupBy::None, GroupBy::None],
        };
        // Now the Artist node keys on `album_artist`; "VA" groups Carol + Dave.
        let va = query_tracks_for_node(&conn, BrowserNodeKind::Artist, "VA", "", "", None, &g)?;
        assert_eq!(va.len(), 2);
        // And "Alice" (album_artist) still resolves her two tracks.
        let alice =
            query_tracks_for_node(&conn, BrowserNodeKind::Artist, "Alice", "", "", None, &g)?;
        assert_eq!(alice.len(), 2);
        Ok(())
    }

    /// The node reached by following `path` of keys down the tree.
    fn tree_node<'a>(nodes: &'a [LibraryTreeNode], path: &[&str]) -> &'a LibraryTreeNode {
        let (first, rest) = path.split_first().expect("non-empty path");
        let node = nodes
            .iter()
            .find(|node| node.key == *first && node.kind != BrowserNodeKind::All)
            .unwrap_or_else(|| panic!("no node {first}"));
        if rest.is_empty() {
            node
        } else {
            tree_node(&node.children, rest)
        }
    }

    #[test]
    fn group_tracks_stay_under_parents() -> MediaResult<()> {
        let conn = setup_db()?;
        for (path, artist, genre, format) in [
            ("/a1", "Alice", "Rock", "MP3"),
            ("/a2", "Alice", "Pop", "FLAC"),
            ("/b1", "Bob", "Rock", "MP3"),
        ] {
            let mut track = track(path, artist, artist, "Hits", genre, 2000);
            track.format = Some(format.into());
            insert_track(&conn, &track)?;
        }
        let artist_album = [GroupBy::Artist, GroupBy::Album, GroupBy::None];
        let artist_year_album = [GroupBy::Artist, GroupBy::Year, GroupBy::Album];
        let genre_artist = [GroupBy::Genre, GroupBy::Artist, GroupBy::None];
        let format_artist = [GroupBy::Format, GroupBy::Artist, GroupBy::None];
        let artist_format = [GroupBy::Artist, GroupBy::Format, GroupBy::None];
        let cases: [(_, &[&str], &[&str]); 9] = [
            (format_artist, &["MP3"], &["/a1", "/b1"]),
            (format_artist, &["MP3", "Alice"], &["/a1"]),
            (artist_format, &["Alice", "FLAC"], &["/a2"]),
            (artist_album, &["Alice", "Hits"], &["/a1", "/a2"]),
            (artist_album, &["Bob", "Hits"], &["/b1"]),
            (
                artist_year_album,
                &["Alice", "2000", "Hits"],
                &["/a1", "/a2"],
            ),
            (artist_year_album, &["Bob", "2000", "Hits"], &["/b1"]),
            (artist_year_album, &["Bob", "2000"], &["/b1"]),
            (genre_artist, &["Rock", "Alice"], &["/a1"]),
        ];
        for (levels, path, expected) in cases {
            let grouping = LibraryGrouping { levels };
            let tree = build_library_tree_snapshot(&conn, &grouping, "", None);
            let node = tree_node(&tree.level0, path);
            let tracks = query_tracks_for_node(
                &conn,
                node.kind,
                &node.key,
                &node.secondary,
                "",
                None,
                &grouping,
            )?;
            let mut paths: Vec<_> = tracks
                .iter()
                .map(|track| track.file_path.as_str())
                .collect();
            paths.sort_unstable();
            assert_eq!(paths, expected, "{levels:?} {path:?}");
        }
        Ok(())
    }

    #[test]
    fn album_artist_filters_at_own_level() -> MediaResult<()> {
        let conn = setup_db()?;
        seed_library(&conn)?;
        let album_artist_first = [GroupBy::AlbumArtist, GroupBy::Artist, GroupBy::Album];
        let album_artist_last = [GroupBy::Genre, GroupBy::Album, GroupBy::AlbumArtist];
        let cases: [(_, &[&str], &[&str]); 4] = [
            (album_artist_first, &["VA"], &["/m/c1.mp3", "/m/c2.mp3"]),
            (album_artist_first, &["VA", "Carol"], &["/m/c1.mp3"]),
            (album_artist_first, &["VA", "Carol", "Comp"], &["/m/c1.mp3"]),
            (
                album_artist_last,
                &["Pop", "Comp", "VA"],
                &["/m/c1.mp3", "/m/c2.mp3"],
            ),
        ];
        for (levels, path, expected) in cases {
            let grouping = LibraryGrouping { levels };
            let tree = build_library_tree_snapshot(&conn, &grouping, "", None);
            let node = tree_node(&tree.level0, path);
            let tracks = query_tracks_for_node(
                &conn,
                node.kind,
                &node.key,
                &node.secondary,
                "",
                None,
                &grouping,
            )?;
            let mut paths: Vec<_> = tracks
                .iter()
                .map(|track| track.file_path.as_str())
                .collect();
            paths.sort_unstable();
            assert_eq!(paths, expected, "{levels:?} {path:?}");
        }
        Ok(())
    }

    #[test]
    fn various_artists_node_returns_compilation_tracks() -> MediaResult<()> {
        let conn = setup_db()?;
        seed_library(&conn)?;
        let tracks = query_tracks_for_node(
            &conn,
            BrowserNodeKind::VariousArtists,
            "",
            "",
            "",
            None,
            &artist_grouping(),
        )?;
        // Only the two-artist "Comp" album qualifies.
        assert_eq!(tracks.len(), 2);
        assert!(tracks.iter().all(|t| t.album.as_deref() == Some("Comp")));
        Ok(())
    }

    #[test]
    fn compilations_are_albums_of_several_artists() -> MediaResult<()> {
        let conn = setup_db()?;
        for (path, artist, album_artist, album) in [
            // One title, two artists' own albums.
            ("/queen/1", "Queen", "Queen", "Greatest Hits"),
            ("/abba/1", "ABBA", "ABBA", "Greatest Hits"),
            ("/queen2/1", "Queen", "", "Live"),
            ("/abba2/1", "ABBA", "", "Live"),
            // A guest song.
            ("/ana/1", "Ana", "Ana", "Mar"),
            ("/ana/2", "Ana & Bia", "Ana", "Mar"),
            // Real ones, the first with the title of an artist's album.
            ("/va/1", "Carol", "Various Artists", "Greatest Hits"),
            ("/mix/1", "Carol", "", "Mix"),
            ("/mix/2", "Dave", "", "Mix"),
            // One artist's, with a song that names none.
            ("/eva/1", "Eva", "", "Sol"),
            ("/eva/2", "", "", "Sol"),
            // Songs without an album share none.
            ("/loose/1", "Carol", "", ""),
            ("/loose/2", "Dave", "", ""),
        ] {
            insert_track(&conn, &track(path, artist, album_artist, album, "", 2000))?;
        }
        let tree = build_library_tree_snapshot(&conn, &artist_grouping(), "", None);
        let various = tree_node(&tree.level0, &["__various_artists__"]);
        let paths = |node: &LibraryTreeNode| -> MediaResult<Vec<String>> {
            let tracks = query_tracks_for_node(
                &conn,
                node.kind,
                &node.key,
                &node.secondary,
                "",
                None,
                &artist_grouping(),
            )?;
            Ok(tracks.into_iter().map(|track| track.file_path).collect())
        };
        assert_eq!(paths(various)?, ["/va/1", "/mix/1", "/mix/2"]);
        let albums = [
            ("Greatest Hits", &["/va/1"][..]),
            ("Mix", &["/mix/1", "/mix/2"]),
        ];
        assert_eq!(various.children.len(), albums.len());
        for (node, (album, songs)) in various.children.iter().zip(albums) {
            assert_eq!(node.label, album);
            assert_eq!(paths(node)?, songs);
            let listed: Vec<_> = node.children.iter().map(|song| song.key.as_str()).collect();
            assert_eq!(listed, songs);
        }
        Ok(())
    }

    #[test]
    fn songs_without_a_tag_form_a_last_group() -> MediaResult<()> {
        let conn = setup_db()?;
        let mut untagged = track("/none", "", "", "", "", 0);
        (untagged.artist, untagged.album, untagged.year) = (None, None, None);
        insert_track(&conn, &untagged)?;
        insert_track(&conn, &track("/ana/1", "Ana", "Ana", "Mar", "", 2000))?;
        insert_track(&conn, &track("/ana/2", "Ana", "Ana", "", "", 2000))?;
        let grouping = LibraryGrouping {
            levels: [GroupBy::Artist, GroupBy::Album, GroupBy::Year],
        };
        let tree = build_library_tree_snapshot(&conn, &grouping, "", None);
        let labels = |nodes: &[LibraryTreeNode]| -> Vec<String> {
            nodes.iter().map(|node| node.label.clone()).collect()
        };
        assert_eq!(
            labels(&tree.level0),
            ["All Tracks", "Ana", "Unknown Artist"]
        );
        let ana = tree_node(&tree.level0, &["Ana"]);
        assert_eq!(labels(&ana.children), ["Mar", "Unknown Album"]);
        let paths: [(&[&str], &str); 2] =
            [(&["Ana", "", "2000"], "/ana/2"), (&["", "", ""], "/none")];
        for (path, song) in paths {
            let node = tree_node(&tree.level0, path);
            let tracks = query_tracks_for_node(
                &conn,
                node.kind,
                &node.key,
                &node.secondary,
                "",
                None,
                &grouping,
            )?;
            let found: Vec<_> = tracks.iter().map(|track| &track.file_path).collect();
            assert_eq!(found, [song], "{path:?}");
        }
        Ok(())
    }

    #[test]
    fn tree_empty_library_is_default() -> MediaResult<()> {
        let conn = setup_db()?;
        let tree_snapshot = build_library_tree_snapshot(&conn, &artist_grouping(), "", None);
        assert!(tree_snapshot.level0.is_empty());
        Ok(())
    }

    #[test]
    fn tree_songs_view_emits_flat_file_leaves() -> MediaResult<()> {
        let conn = setup_db()?;
        seed_library(&conn)?;
        let songs = LibraryGrouping {
            levels: [GroupBy::None, GroupBy::None, GroupBy::None],
        };
        let tree_snapshot = build_library_tree_snapshot(&conn, &songs, "", None);
        assert_eq!(tree_snapshot.level0.len(), 5);
        assert!(
            tree_snapshot
                .level0
                .iter()
                .all(|node| node.kind == BrowserNodeKind::File && node.children.is_empty())
        );
        Ok(())
    }

    #[test]
    fn artist_tree_order_all_various_groups() -> MediaResult<()> {
        let conn = setup_db()?;
        seed_library(&conn)?;
        let tree_snapshot = build_library_tree_snapshot(&conn, &artist_grouping(), "", None);

        // First node is "All Tracks" carrying the total count.
        assert_eq!(tree_snapshot.level0[0].kind, BrowserNodeKind::All);
        assert_eq!(tree_snapshot.level0[0].count, 5);

        // The compilation bucket appears under an artist top level.
        let various_artists_node = tree_snapshot
            .level0
            .iter()
            .find(|node| node.kind == BrowserNodeKind::VariousArtists);
        assert_eq!(various_artists_node.map(|node| node.count), Some(2));
        let comp_files: Vec<_> = various_artists_node
            .and_then(|node| node.children.first())
            .map_or_default(|comp| comp.children.iter().map(|file| file.key.as_str()).collect());
        assert_eq!(comp_files, ["/m/c1.mp3", "/m/c2.mp3"]);

        // Artist groups: Alice, Bob, Carol, Dave, each a leaf level (depth 1)
        // whose children are file nodes.
        let artist_nodes: Vec<_> = tree_snapshot
            .level0
            .iter()
            .filter(|node| node.kind == BrowserNodeKind::Artist)
            .collect();
        assert_eq!(artist_nodes.len(), 4);
        let alice = artist_nodes.iter().find(|node| node.key == "Alice");
        assert_eq!(alice.map(|node| node.count), Some(2));
        assert_eq!(alice.map(|node| node.children.len()), Some(2));
        assert!(alice.is_some_and(|node| {
            node.children
                .iter()
                .all(|child| child.kind == BrowserNodeKind::File)
        }));
        Ok(())
    }

    #[test]
    fn tree_groups_sort_case_insensitively() -> MediaResult<()> {
        let conn = setup_db()?;
        for (path, artist) in [
            ("/m/1.mp3", "beta"),
            ("/m/2.mp3", "alpha"),
            ("/m/3.mp3", "Alpha"),
        ] {
            insert_track(&conn, &track(path, artist, artist, "", "", 2000))?;
        }
        let tree_snapshot = build_library_tree_snapshot(&conn, &artist_grouping(), "", None);
        let artists: Vec<_> = tree_snapshot
            .level0
            .iter()
            .filter(|node| node.kind == BrowserNodeKind::Artist)
            .map(|node| node.key.as_str())
            .collect();
        assert_eq!(artists, ["Alpha", "alpha", "beta"]);
        Ok(())
    }

    #[test]
    fn two_levels_nest_albums_under_artists() -> MediaResult<()> {
        let conn = setup_db()?;
        seed_library(&conn)?;
        let grouping = LibraryGrouping {
            levels: [GroupBy::Artist, GroupBy::Album, GroupBy::None],
        };
        let tree_snapshot = build_library_tree_snapshot(&conn, &grouping, "", None);
        let alice = tree_snapshot
            .level0
            .iter()
            .find(|node| node.kind == BrowserNodeKind::Artist && node.key == "Alice");
        // Alice → album "Debut" → two file leaves.
        assert_eq!(alice.map(|node| node.children.len()), Some(1));
        let debut = alice.and_then(|node| node.children.first());
        assert_eq!(debut.map(|node| node.kind), Some(BrowserNodeKind::Album));
        assert_eq!(debut.map(|node| node.key.as_str()), Some("Debut"));
        assert_eq!(debut.map(|node| node.children.len()), Some(2));
        assert!(debut.is_some_and(|node| {
            node.children
                .iter()
                .all(|child| child.kind == BrowserNodeKind::File)
        }));
        Ok(())
    }

    #[test]
    fn various_bucket_needs_artist_top_level() -> MediaResult<()> {
        let conn = setup_db()?;
        seed_library(&conn)?;
        let grouping = LibraryGrouping {
            levels: [GroupBy::Genre, GroupBy::None, GroupBy::None],
        };
        let tree_snapshot = build_library_tree_snapshot(&conn, &grouping, "", None);
        assert!(
            tree_snapshot
                .level0
                .iter()
                .all(|node| node.kind != BrowserNodeKind::VariousArtists)
        );
        Ok(())
    }
}
