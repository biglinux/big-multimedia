# big-media-components

Media UI components and helpers shared by `big-audio-player` and
`big-video-player`. Sits above `big-media-widgets`, big-gtk-kit's `big-relm4-components` and `big-audio-effects`.

## Modules

- `audio`: audio metadata labels and equalizer settings parsing.
- `bytes`, `time`, `track_labels`, `playlist_order`: pure formatting and
  ordering helpers.
- `ffmpeg`: codec label maps.
- `media`: file metadata dialog, media file types, thumbnails.
- `key_answer`, `seek_bar`: what a screen reader hears of a key and of the
  place in the media.
- `mpv_color`: mpv's color text.
- `playback`: audio transport controls and the play queue model.
- `player_chrome`, `surface`: player chrome and fullscreen/OSD surface API.
- `preference_rows`, `initials_avatar`: shared widgets.
- `text`: translation hook installed by each app.

## Validate a change

```sh
cargo test --locked -p big-media-components
```

## License

MIT
