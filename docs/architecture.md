# Workspace architecture

How the Big Multimedia workspace is split into crates, and where a change
belongs.

## Crates

```text
big-audio-converter/         Package recipe (PKGBUILD) of the audio converter
big-media-converter/         Package recipe (PKGBUILD) of the program that converts for the others
big-audio-player/            Package recipe (PKGBUILD) of the audio player
big-video-player/            Package recipe (PKGBUILD) of the video player
crates/
├── big-video-player/        Video player (binary)
├── big-audio-player/        Audio player (binary)
├── big-audio-converter/     Audio converter (binary)
├── big-media-converter/     Runs a conversion for a window (binary without GTK)
├── media-runtime/           big-media-runtime: mpv engine, casting, probing, settings, translations
├── foundation/              big-media-allocator, big-audio-effects, big-media-engines, big-mpv-render, big-media-data,
│                            big-media-convert
├── app/                     big-media-app, big-media-app-core: actions, MPRIS, dialogs, shortcuts
└── ui/
    ├── generic/big-media-widgets        Relm4/libadwaita widgets beyond big-gtk-kit's components
    └── media/big-media-components       Media chrome, transport, metadata dialogs
        media/big-converter-ui           Progress and FFmpeg log of the converters
        media/big-player-ui              Panels shared by the players
third_party/relm4/           Relm4 with a lifetime patch
```

Both players run on one playback engine, `big-media-runtime`, and one set of
interface components, so they look, sound and behave alike. The runtime's
module map and subprocess rules are in
[its architecture notes](../crates/media-runtime/ARCHITECTURE.md).

- Each program keeps its own `resources/` (desktop file, AppStream metadata,
  icon) and `build.rs`, and each player its `application-assets/` (GResource
  CSS).
- The only external BigLinux dependency is
  [big-gtk-kit](https://github.com/biglinux/big-gtk-kit), the shared GTK
  building blocks.
- The workspace `Cargo.toml`, `clippy.toml`, `deny.toml`,
  `rust-toolchain.toml` and `LICENSE` live at the root. `clippy.toml` bans GTK
  and libadwaita calls that leak or misbehave in the pinned versions;
  [Native library limits](native-library-limits.md) explains why.

## Conversion

Neither player converts media on its own. The video player's edit mode and the
audio player's Trim & Export and Convert open `big-video-converter-gui` or
`big-audio-converter-gui` with the file and the parts to keep
(`--segments=START-END,...`), through `big_media_runtime::converter_handoff`.

The audio converter starts `big-media-converter --request` for each conversion
(`big_media_convert::Running`) and gives it the job as one line of JSON; the
program answers with one line for each progress, log line and finished file. A
fault of a conversion, or the memory it takes, so ends with that program and
never reaches the window. Closing the program's standard input stops it.

## Translations

Both players share one gettext catalog in
[`crates/media-runtime/po`](../crates/media-runtime/po). Regenerate the
template after changing user-facing text:

```sh
crates/media-runtime/po/regen-pot.sh
```
