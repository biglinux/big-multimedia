# big-media-converter

The program that converts, without a window. The converters' windows start it for
each conversion, so a crash or the memory FFmpeg takes never reaches them.

It is a thin caller of
[`big-media-convert`](../foundation/big-media-convert/README.md), started in two ways:

- `big-media-converter --request` reads one job from its standard input as a line of
  JSON, and answers with a line for each progress, log line and finished file. It
  stops when its standard input closes. `big_media_convert::Request` and `Answer`
  are the messages; both sides come from the same source, so they are no public
  format.
- `big-video-converter VIDEO`, a link to it, converts one video at a terminal. Its
  settings are environment variables, which scripts use: their names stay.
  `big-video-converter --help` lists them, from `src/help.txt`.

```sh
cargo build --locked -p big-media-converter
ln -s big-media-converter target/debug/big-video-converter
video_encoder=h265 target/debug/big-video-converter ~/Videos/holiday.mkv
```

## Validate a change

```sh
cargo nextest run --locked -p big-media-converter
```

The tests run the built program with the installed FFmpeg.

## License

MIT
