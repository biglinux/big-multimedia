# big-media-engines

Display-free media helpers shared by the BigLinux media players. The crate
forbids `unsafe` and has no GTK dependency.

## Modules

- `media_files`: audio/video extension sets and path predicates.
- `queue`: the play-queue model (order, shuffle, repeat).
- `url`: the schemes a media target may use, percent-encoding, and addresses
  without their secrets for the log.
- `radio_browser` (feature `radio-browser`): Radio-Browser API response parser.

Playlist files and TV lists are read in `big-media-runtime` (`media::playlist_scan`,
`media::iptv`). The conversion engine is
[`big-media-convert`](../big-media-convert/README.md).

## Validate a change

```sh
cargo test --locked -p big-media-engines --all-features
```

## License

MIT
