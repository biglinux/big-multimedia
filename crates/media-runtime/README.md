# big-media-runtime

GPL media engine shared by `big-audio-player` and `big-video-player`: libmpv
playback and rendering, casting, media probing and the helpers both players use.

It holds the libmpv backend and render paths, the client of the BigNetScreen
TV daemon, media probing, playlist and TV list reading, closing a window with
changes unsaved, and the translations of every program here. `src/lib.rs` lists
its modules. The settings, the music library and the radio and podcast clients are
in [`big-media-data`](../foundation/big-media-data/README.md).

Conversion is not part of this crate: `converter_handoff` opens the
window of the audio converter with the file and the marked segments.

## Features

| Feature | Pulls in |
|---|---|
| (default) | GTK, libmpv and the modules both players need |
| `audio` | SQLite music library and radio data |
| `video` | mpv render pipeline (DMA-BUF offload, OpenGL, in memory, shaders) |

## Resources and translations

`build.rs` compiles `data/audio-resources` (the audio player's sleep-timer
illustrations) into the GResource bundle exposed by `resources`. `po/` holds
the single gettext catalog for the whole workspace; regenerate the template
with `po/regen-pot.sh`.

[How it works](ARCHITECTURE.md): its threads, the programs it starts and its safety
rules.

## Validate a change

```sh
cargo test --locked -p big-media-runtime --all-features
```

Each `#[ignore]`d test names the isolated environment it needs;
[Testing](../../docs/testing.md) builds them.
