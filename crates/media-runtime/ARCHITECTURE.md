# Architecture: big-media-runtime

## Modules

Everything except the `big-media-data` re-exports is behind a feature (see the
README).

- `player/`: `mpv_backend/` (libmpv client, properties, audio filter chain,
  screenshots, GL/EGL render paths: `fast_render`, `offload_renderer`,
  `egl_dmabuf`, `software_frames`, `video_surface`), `queue.rs` (audio play
  queue), `thumbnail.rs` (seek-bar hover frames via ffmpeg).
- `cast/`: `daemon.rs`, the D-Bus client of BigNetScreen, which owns
  Chromecast/DLNA discovery, streaming and conversion, and `tv.rs`, the
  "Play on a TV" page and card both players show.
- `media/`: playlist parsing and folder scans (`playlist_scan/`), IPTV M3U
  and provider store (`iptv/`), ffprobe metadata cache, native MP4/MKV
  duration readers, fuzzy search, thumbnails, the playlist save picker
  (`playlist_export.rs`).
- `settings/`: re-exports `big_media_data::settings` plus the GTK adapters:
  save status and close draining (`saving.rs`) and
  the msgid anchors for dynamically chosen status text (`messages.rs`).
- `app.rs`: process boot, the About dialog and the opened-files slot.
- `audio_effects/`: equalizer, noise reduction and the voice strength slider
  bound to mpv and settings.
- `converter_handoff.rs`, `db_query.rs`, `theming.rs`: the audio converter's
  window, off-thread library queries and custom themes.
- `playback_shortcuts.rs`, `shortcut_capture.rs`: the keys both players share
  and the dialog that changes one.
- `sleep_timer.rs`, `power.rs`: the sleep timer, and the countdown before the
  computer suspends or shuts down.
- `recent.rs`, `resources.rs`: recent-file store, the compiled GResource
  bundles and the illustrations built from them.

Dependencies point one way: this crate uses `big-media-data`,
`big-media-engines`, `big-os-kit` and `big-gtk-kit` (both from big-gtk-kit),
`big-media-app`, `big-relm4-components` (big-gtk-kit), `big-media-widgets`,
`big-media-components`, `big-player-ui`, `big-audio-effects` and
`big-mpv-render`; none of them depends on it.

## Threads

- The GTK main loop drives the players; there is no async runtime.
- libmpv events are read on a dedicated thread, woken by mpv's wakeup
  callback, and forwarded to the main loop.
- Every subprocess and blocking probe runs off the GTK thread
  (`gio::spawn_blocking` or a worker thread).

## Caches and state

- The metadata cache (`metadata_cache.json`) and generated thumbnails live
  under `$XDG_CACHE_HOME`; recent files under `$XDG_STATE_HOME`. Without
  those directories (no `HOME`) nothing is written: the metadata cache stays
  in memory, thumbnails are not generated and no recent files are kept.
- Cache and state files are replaced by an atomic rename without `fsync`; a
  thumbnail is rendered to a hidden sibling and renamed into place.

## Subprocesses

All but the converter go through `big_os_kit::subprocess::BigSubprocessSpec`
(argv arrays, no shell). The converter starts through `gio::AppInfo`, so the
compositor gets an activation token and raises its window.

| Site | Program |
|---|---|
| `player/thumbnail.rs`, `media/thumbnail.rs` | `ffmpeg`, `ffprobe` |
| `media/metadata_cache/` | `ffprobe`, through `big_media_data::media_probe` |
| `media/iptv/keyring.rs` | `secret-tool` |
| `converter_handoff.rs` | `big-audio-converter-gui` |

Program names are fixed strings. User paths are passed as separate argv
elements, after `--` where the tool accepts it.

## Security notes

- `unsafe` is limited to the libmpv/EGL/GL FFI and the bootstrap environment
  and locale calls in `app.rs`; `unsafe_op_in_unsafe_fn` and
  `not_unsafe_ptr_arg_deref` are enforced in `Cargo.toml`.
- IPTV lists are read up to 64 MiB and playlist files up to 16 MiB; entries that resolve under `/etc`,
  `/proc`, `/sys`, `/dev`, `/root` or `/boot` are dropped.
- Strings from the cast daemon are validated against the expected D-Bus types
  and escaped before they reach markup.
- SQL goes through parameterized queries in `big-media-data`;
  `tests/sql_injection.rs` is the regression test.

## Tests

Unit tests live next to the code. `tests/sql_injection.rs` needs `ui`;
`tests/filter_chain_props.rs` (proptest) needs `ui` and `fuzz`. Tests that
need a session, a sound server, a Secret Service, GVfs or a BigNetScreen daemon
of their own are `#[ignore]`d with the environment they expect.
