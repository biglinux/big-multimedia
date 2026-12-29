# Big Audio Converter

Convert music and recordings, remove their pauses and keep only the segments you want.

![Big Audio Converter with four files in its list, the options at the left and two segments marked on the drawing of the sound](../../docs/screenshots/audio-converter-main.png)

- Converts to MP3, M4A, Opus, FLAC, WAV and Ogg Vorbis, and saves the sound of a
  video.
- Marks the segments to keep or remove with clicks on the drawing of the sound, and
  plays the result before converting.
- Removes the pauses between sentences and the noise around a voice.
- Goes on converting when the window closes, and keeps what FFmpeg said in the details
  of each file.

## Install

On BigLinux it comes with Big Audio Player:

```sh
sudo pacman -S big-audio-player
```

Remove Pauses also needs the `dpdfnet-native` package.

## Use

Open Big Audio Converter from the applications menu, or choose it in the menu of a
sound file in the file manager. Add the files, choose the format and select Convert.
To keep only a segment, click the drawing of the sound where it begins and where it
ends.

## How it is made

The conversion is [`big-media-convert`](../foundation/big-media-convert/README.md),
run by [`big-media-converter`](../big-media-converter) apart from the window.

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
