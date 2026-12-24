# Big Audio Converter

The window of the BigLinux audio converter: a queue of audio and video files,
the options of the output, and what became of each file. A panel draws the
sound, marks the parts to keep or remove and plays it as it will be converted.
The conversion itself is [`big-media-convert`](../foundation/big-media-convert/README.md).

It is not packaged yet: it lacks the removal of pauses that the installed
converter has.

```sh
cargo run --locked -p big-audio-converter -- ~/Music/song.flac
```

`--segments=START-END[,START-END...]` gives the files the parts to keep, in
seconds, and `--join` puts the parts of a file into one. The players hand over
files this way.

## Settings

`~/.config/audio-converter/config.json`, with the keys of the installed
converter. Keys this program does not know are kept, and a file it cannot read
is set aside as `config.invalid.json`.

## Validate a change

```sh
cargo nextest run --locked -p big-audio-converter
```

The tests of the window are ignored there; CONTRIBUTING.md says how to run them
without a window reaching the desktop.

## License

The source is MIT. The program links `big-media-runtime`, so the binary is
distributed under GPL-3.0-or-later.
