# Big Video Converter

The window of the BigLinux video converter: a list of videos, the options of
the new files, and what became of each one. A row says what will happen to its
video before anything is converted: a video already in the chosen codec is
copied without loss, and what the new file cannot hold is told there. Each video
can also differ from the others in its preset, size, turn, black borders and tracks.
The conversion itself is [`big-media-convert`](../foundation/big-media-convert/README.md),
run by [`big-media-converter`](../big-media-converter) apart from the window: it
goes on when the window closes, and what FFmpeg says is in the details of each video.

The window is a library: [`big-video-player`](../big-video-player/README.md)
opens it, from its own menus or when it is started as `big-video-converter-gui`,
and its [recipe](../../big-video-player/PKGBUILD) packages both. The player gives
a video with the changes made in it (`Edits`: the segments to keep, the frame, the
colors and the sound), and the same video may be in the list once for each.
`resources/` holds the desktop entry, the AppStream metadata, the icon, the
drawings of the options and the entries of the menus of Dolphin, Nemo and Files.

```sh
cargo build --locked -p big-media-converter -p big-video-player
ln -s big-video-player target/debug/big-video-converter-gui
target/debug/big-video-converter-gui ~/Videos/holiday.mkv
```

## At a terminal

`big-video-converter` converts one video without a window, and
`big-video-converter --help` lists its settings, which are environment variables:

```sh
video_encoder=h265 video_quality=high big-video-converter ~/Videos/holiday.mkv
segments=10+5,60+20 output_file=best.mp4 big-video-converter ~/Videos/holiday.mkv
```

It is another name of `big-media-converter`, as the package installs it.

## Settings

`~/.config/big-video-converter/settings.json`. The names of its keys stay, as
files written by earlier versions have them. Keys this program does not know are
kept, and a file it cannot read is set aside as `settings.invalid.json`.

`~/.local/state/big-video-converter` has what waits for another day: the videos a
conversion left in `unfinished.json` and the edits in `edits.json`. The titles
and shapes drawn over videos are in `~/.cache/big-video-converter/drawn`.

## Presets

A preset is a TOML file with choices for new videos; what it does not say stays
as chosen. Those of the program are in [`presets/`](presets), and a person's own
in `~/.config/big-video-converter/presets`, where those made for earlier
versions still work. A file there takes the place of the program's with the same
name. [`presets/assistant.txt`](presets/assistant.txt) is what the window gives a
person to ask an AI assistant for one, and lists every key.

## Validate a change

```sh
cargo nextest run --locked -p big-video-converter
```

The tests of the window are ignored there; [Testing](../../docs/testing.md) says how to
run them without a window reaching the desktop.

## License

The source is MIT. The program that opens it links `big-media-runtime`, so the
binary is distributed under GPL-3.0-or-later.
