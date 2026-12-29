# big-media-components

Media UI components and helpers shared by `big-audio-player` and
`big-video-player`. It may know playback, not settings: those are in
`big-player-ui`. It builds on `big-media-widgets` and big-gtk-kit.

## Modules

- `audio`: audio metadata labels and equalizer settings parsing.
- `time`, `track_labels`, `playlist_order`: pure formatting and
  ordering helpers.
- `ffmpeg`: codec label maps.
- `media`: the file details dialog and pictures loaded for it.
- `key_answer`, `seek_bar`: what a screen reader hears of a key and of the
  place in the media.
- `mpv_color`: mpv's color text.
- `playback`: audio transport controls and the cut timeline.
- `player_chrome`, `surface`: player chrome and fullscreen/OSD surface API.
- `preference_rows`, `initials_avatar`: shared widgets.
- `text`: translation hook installed by each app.

## Validate a change

```sh
cargo test --locked -p big-media-components
```

## License

MIT
