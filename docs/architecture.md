# Workspace architecture

How the Big Multimedia workspace is split into crates, and where a change
belongs.

## Crates

```text
big-media-converter/         Package recipe (PKGBUILD) of the program that converts for the others
big-audio-player/            Package recipe (PKGBUILD) of the audio player and converter
big-video-player/            Package recipe (PKGBUILD) of the video player and converter
crates/
├── big-video-player/        Video player, with the converter's window (binary)
├── big-audio-player/        Audio player, with the converter's window (binary)
├── big-video-converter/     The video converter's window (library)
├── big-audio-converter/     The audio converter's window (library)
├── big-media-converter/     Runs a conversion for a window (binary without GTK)
├── media-runtime/           big-media-runtime: mpv engine, casting, probing, settings, translations
├── foundation/              big-media-allocator, big-audio-effects, big-media-engines, big-mpv-render, big-media-data,
│                            big-media-convert
├── app/                     big-media-app: actions, MPRIS, the tray, shortcuts, recent files
└── ui/
    ├── generic/big-media-widgets        Relm4/libadwaita widgets beyond big-gtk-kit's components
    └── media/big-media-components       Media chrome, transport, metadata dialogs
        media/big-converter-ui           What the converters' windows share, and the graph parts are marked on
        media/big-player-ui              Panels shared by the players
third_party/relm4/           Relm4 with a lifetime patch
```

Both players run on one playback engine, `big-media-runtime`, and one set of
interface components, so they look, sound and behave alike. The runtime's
module map and subprocess rules are in
[its architecture notes](../crates/media-runtime/ARCHITECTURE.md).

- Each program keeps its own `resources/` (desktop file, AppStream metadata,
  icon), and each player its `build.rs` and `application-assets/` (GResource
  CSS).
- The only external BigLinux dependency is
  [big-gtk-kit](https://github.com/biglinux/big-gtk-kit), the shared GTK
  building blocks.
- The workspace `Cargo.toml`, `clippy.toml`, `deny.toml`,
  `rust-toolchain.toml` and `LICENSE` live at the root. `clippy.toml` bans GTK
  and libadwaita calls that leak or misbehave in the pinned versions;
  [Native library limits](native-library-limits.md) explains why.

## Conversion

Each player and the converter of its kind are one program with two names:
started as `big-audio-converter-gui`, `big-audio-player` opens the converter, and
`big-video-player` does so as `big-video-converter-gui`.
Both windows live in one process, whichever name came first: a later command
line goes to the running program, which answers for the name in it. What a player
sends to its converter so opens as another window.
Each window has its own keys, the converter's on the window and the player's on
the application, its own name in the task bar
(`big_media_runtime::app::name_window`) and its own end: closing one releases
what it holds and leaves the other. The player's style sheet reaches every
window of the program, so its rules for bare elements leave out the converter's.

The video player gives its converter a file with what was changed in it
(`big_video_converter::Edits`): the engine crops, turns and colors by its own
rules, so the player's `edits.rs` translates what mpv shows. Sound alone goes to
the other program, `big-audio-converter-gui`, with the segments to keep
(`--segments=START-END,...`), through `big_media_runtime::converter_handoff`.

The converters start `big-media-converter --request` for each conversion
(`big_media_convert::Running`) and give it the job as one line of JSON; the
program answers with one line for each progress, log line and finished file. A
fault of a conversion, or the memory it takes, so ends with that program and
never reaches the window. Closing the program's standard input stops it.

The same program converts one video at a terminal when it is started as
`big-video-converter`, a link in the package of the video player. Its settings
are environment variables, under the names scripts already use.

## Translations

Both players share one gettext catalog in
[`crates/media-runtime/po`](../crates/media-runtime/po). Regenerate the
template after changing user-facing text:

```sh
crates/media-runtime/po/regen-pot.sh
```
