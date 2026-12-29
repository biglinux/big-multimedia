# Big Video Player

Hardware-accelerated video player for BigLinux: local files and folders, IPTV
and online video, with subtitles.

![Big Video Player playing a demo clip with the Files panel open on its folder](../../docs/screenshots/video-player-files.png)

It is built on libmpv with a GL render path, and plays on a TV through the
BigNetScreen daemon. A member of the big-multimedia workspace; see the root
[README](../../README.md).

The player converts nothing itself. The same program holds Big Video Converter
([`big-video-converter`](../big-video-converter/README.md)), which it opens when
started as `big-video-converter-gui`, and which takes a video from the player
with what was changed in it. Sound alone goes to `big-audio-converter-gui`,
through `big_media_runtime::converter_handoff`.

## Install

On BigLinux the player comes from the official repositories:

```sh
sudo pacman -S big-video-player
```

To build the package from a checkout, run `makepkg -si` in
[`big-video-player/`](../../big-video-player/PKGBUILD) at the repository root.

## Use

Open a video from the file manager, or start the player with one:

```sh
big-video-player ~/Videos/movie.mkv
```

The video's folder fills the Files panel, which the folder button at the top
left or F9 opens, and playback continues through that folder. Move the
pointer over the video to show the controls.

| Key | Action |
|---|---|
| Space | Play or pause |
| Left, Right | Seek 5 seconds |
| F | Toggle fullscreen |
| Ctrl+O | Open a file |
| Ctrl+U | Open a URL |

Shortcuts, in the main menu, lists every shortcut and changes it.

## Features

- **Hardware decoding** through VAAPI, VDPAU and NVDEC, on a GL render path
  with a software fallback.
- **Every common format**: MP4, MKV, WebM, MOV, AVI and anything else mpv
  plays, plus DVD and Blu-ray discs, ISO images and folders.
- **Subtitles** with a secondary track and imported files; named styles and
  fine control of font, color and border, previewed on the playing video; and
  a sync ruler the video shows through while it moves.
- **Picture and sound**: brightness, contrast and color, zoom, crop and
  rotation, HDR tone mapping, an equalizer drawn as a response curve, sound
  sync, imported audio tracks, upscaling shaders (FSR, RAVU and Anime4K),
  grain reduction, sharpening and artistic effects.
- **Streams and TV**: online video, IPTV playlists and Xtream providers, and
  playback on a TV on the same network.
- **Library at hand**: a folder browser and a play queue in a side panel,
  thumbnail previews on the seek bar, and chapters.
- **Cutting**: the scissors button marks the segments that stay or leave on a
  filmstrip (I and O at the playhead, or by dragging) and saves them in a new
  video without closing the player.
- **Editing and converting**: Edit Video and Convert Video in the right-click
  menu open the playing video in the editor and in the converter, windows of
  the same program; Save Only the Sound opens it in Big Audio Converter.
- **Desktop integration**: MPRIS for media keys and the desktop's player
  controls, a sleep timer, screenshots, and configurable keyboard shortcuts.

## Command line

```sh
big-video-player [--new-window] [--maximized] [FILE|URI...]
```

- One local file plays and puts its folder in the sidebar; playback continues
  through that folder in the sidebar's sort order.
- One playlist file (`.m3u`, `.m3u8`, `.pls`) plays its entries.
- One URL plays the stream. The schemes are `http`, `https`, `rtsp`, `rtsps`,
  `rtmp`, `rtmps`, `udp`, `rtp`, `srt`, `mms`, `dvd` and `bd`.
- Several arguments play the media files among them, in the order given.
- Without `--new-window`, a second launch hands its files to the window already
  open, or raises it, and exits. `--new-window` starts a separate player instead.
- `--maximized` opens the window maximized. A launch handed to the running
  player leaves that window's size as it is.

`--help` lists the options; `--help-gapplication` adds GLib's
`--gapplication-service`, which only D-Bus activation uses.

| Exit status | Meaning |
|---|---|
| 0 | The player ran and closed, or handed its files to the running player |
| 1 | GLib refused the command line, such as an unknown option, or GTK could not open a display; the reason is printed |

## Layout

- `src/main.rs` calls `run()` in `src/lib.rs`; `lib.rs` also exposes
  `open_in_application` and `open_paths` for multicall hosts (big-host,
  big-modules).
- `src/video/app.rs`: the `adw::Application` subclass (actions, accelerators,
  file-open broker).
- `src/video/ui/video_shell/`: the root Relm4 component that owns the mpv
  backend, the render surface, MPRIS and the cutting screen (`cutting/`).
- `src/video/ui/`: the editor (`editor/`), what it shares with the cutting screen
  to mark parts of a video (`marking/`), controls bar, browser sidebar,
  preferences, appearance, filters and IPTV components.
- `application-assets/resources/`: GResource CSS.
- `resources/`: desktop file, AppStream metadata and icon.

## Build and run

```sh
cargo run --locked -p big-video-player
```

## License

GPL-3.0-or-later (see the repository `LICENSE`).
