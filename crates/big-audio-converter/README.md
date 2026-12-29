# Big Audio Converter

The window of the BigLinux audio converter: a queue of audio and video files,
the options of the output, and what became of each file. A panel draws the
sound, marks the segments to keep or remove and plays it as it will be converted.
Remove Pauses finds the silences between sentences with `dpdfnet-enhance`, of
the `dpdfnet-native` package, and marks the speech between them.
The conversion itself is [`big-media-convert`](../foundation/big-media-convert/README.md),
run by [`big-media-converter`](../big-media-converter) apart from the window: it
goes on when the window closes, and what FFmpeg says is in the details of each file.

The window is a library: [`big-audio-player`](../big-audio-player/README.md)
opens it, from its own menus or when it is started as `big-audio-converter-gui`,
and its [recipe](../../big-audio-player/PKGBUILD) packages both. `resources/`
holds the desktop entry, the AppStream metadata, the icons and the entries of the
menus of Dolphin, Nemo and Files.

```sh
cargo build --locked -p big-media-converter -p big-audio-player
ln -s big-audio-player target/debug/big-audio-converter-gui
target/debug/big-audio-converter-gui ~/Music/song.flac
```

`--segments=START-END[,START-END...]` gives the files the segments to keep, in
seconds, and `--join` puts the segments of a file into one. The video player hands
over files this way.

## Settings

`~/.config/audio-converter/config.json`. The names of its keys stay, as files
written by earlier versions have them. Keys this program does not know are kept,
and a file it cannot read is set aside as `config.invalid.json`.

## Validate a change

```sh
cargo nextest run --locked -p big-audio-converter
```

The tests of the window are ignored there; [Testing](../../docs/testing.md) says how to
run them without a window reaching the desktop.

## License

The source is MIT. The program that opens it links `big-media-runtime`, so the
binary is distributed under GPL-3.0-or-later.
