# big-converter-ui

What the windows of the audio and video converters share: the list of files, the
options beside it, the progress area and the waveform.

## Where to start

`src/lib.rs` lists every module. The ones a change usually reaches:

- `queue_list`: the list on screen. A converter says what a row shows by
  implementing `RowContent`.
- `options`: the options beside the list, each opening a card.
- `band::WorkBand`: the area above the list, with the progress and the time left.
- `waveform::Waveform`: the drawing of the sound, where segments are marked. The
  video player's cutting screen uses it too.
- `settings_file::SettingsFile`: the choices, saved as JSON.

What only one converter shows stays in that converter's crate. This crate uses
[`big-media-convert`](../../../foundation/big-media-convert/README.md) for what a
conversion is, and never mpv.

## Validate a change

```sh
cargo nextest run --locked -p big-converter-ui -p big-audio-converter -p big-video-converter
```

The tests of the windows are ignored there; [Testing](../../../../docs/testing.md)
says how to run them.

## License

MIT
