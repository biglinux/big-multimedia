# How big-media-runtime works

The threads, the programs it starts and the safety rules of the crate both players
run on. `src/lib.rs` lists its modules, and
[Where things are](../../docs/architecture.md) leads from a change to its file.

`big-media-runtime` may use every crate of `crates/` except the players and the
converters' windows; none of those it uses depends on it.

## Threads

- The GTK main loop drives the players; there is no async runtime.
- libmpv events are read on a dedicated thread, woken by mpv's wakeup
  callback, and forwarded to the main loop.
- Every subprocess and blocking probe runs off the GTK thread
  (`gio::spawn_blocking` or a worker thread).

## Caches and state

- [Files, passwords and recovery](../../docs/persistence-and-recovery.md#what-is-kept-on-disk)
  lists the files. Without a home directory nothing is written: the metadata cache
  stays in memory, thumbnails are not made and no recent files are kept.
- Cache and state files are replaced by an atomic rename without `fsync`; a
  thumbnail is rendered to a hidden sibling and renamed into place.

## Subprocesses

All but the converter go through `big_os_kit::subprocess::BigSubprocessSpec`
(argv arrays, no shell). The converter starts through `gio::AppInfo`, so the
compositor gets an activation token and raises its window.

| Site | Program |
|---|---|
| `player/thumbnail.rs`, `media/thumbnail.rs` | `ffmpeg` |
| `media/metadata_cache/` | `ffprobe`, through `big_media_data::media_probe` |
| `media/iptv/keyring.rs` | `secret-tool` |
| `converter_handoff.rs` | `big-audio-converter-gui` |

Program names are fixed strings. User paths are passed as separate argv
elements, after `--` where the tool accepts it.

## Security notes

- `unsafe` is limited to the libmpv/EGL/GL FFI and the bootstrap environment
  and locale calls in `app.rs`; `unsafe_op_in_unsafe_fn` and
  `not_unsafe_ptr_arg_deref` are enforced in `Cargo.toml`.
- IPTV lists are read up to 64 MB and playlist files up to 16 MiB; entries that
  resolve under `/etc`, `/proc`, `/sys`, `/dev`, `/root` or `/boot` are dropped.
- Strings from the cast daemon are validated against the expected D-Bus types
  and escaped before they reach markup.
- SQL goes through parameterized queries in `big-media-data`, whose
  `tests/sql_injection.rs` is the regression test.

## Tests

Unit tests live next to the code. Those that need a sound server, a keyring, GVfs or
the TV daemon run as [Testing](../../docs/testing.md) says.
