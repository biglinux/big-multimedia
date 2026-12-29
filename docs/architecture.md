# Where things are

Find the file to change, then the reason the workspace is split the way it is.

## I want to change

`VIDEO` stands for `crates/big-video-player/src/video/ui` and `AUDIO` for
`crates/big-audio-player/src/audio`. The last column is a test to run after the
change: `cargo nextest run NAME`.

### In the video player

| What | Open | Checked by |
|---|---|---|
| Which button stands where in the bar, and which show | `VIDEO/appearance/layout/bar_layout.rs` (the two layouts), `VIDEO/appearance/layout/buttons_group.rs` (the page in Settings) | `default_places_match_zone_defaults` |
| What a button of the bar does | `VIDEO/video_controls_bar/zones.rs` builds the button; the action it names runs in `VIDEO/video_shell/actions.rs` | `every_listed_shortcut_has_target` |
| The card a bar button opens | `crates/ui/media/big-media-components/src/player_chrome.rs` (Volume, Speed, Voice), `VIDEO/video_controls_bar/tracks.rs` (Audio, Subtitles), `VIDEO/video_shell/tv.rs` (Watch on TV) | `end_menus_open_at_their_buttons` |
| The main menu's card (Picture, Effects, Chapters…) | `VIDEO/video_shell/panel.rs`; its first page is `VIDEO/video_shell/panel/home.rs` | |
| The start screen | `VIDEO/video_shell/start_screen.rs` | `latest_videos_open_from_start` |
| What happens when a file, a folder or an address is opened | `VIDEO/video_shell/opening.rs`, `VIDEO/video_shell/opened_list.rs` | `local_file_queues_its_folder` |
| Sharpness, colors and the other picture filters, in the player and in the editor | `VIDEO/filters/filter_specs.rs` | `active_filters_read_back_from_mpv` |
| How subtitles look | `VIDEO/track_options/subtitle_style.rs` | `stored_default_is_classic` |
| Marking and cutting a video | `VIDEO/marking/session.rs` (marks, undo), `VIDEO/video_shell/cutting.rs` (the screen) | `begin_then_finish_makes_cut` |
| How a cut video is written | `crates/foundation/big-media-convert/src/video_cut.rs` | `exact_parts_of_h264` |
| The video editor | `VIDEO/editor.rs`, then the folder of what you change: `VIDEO/editor/row/` (the videos in a row), `VIDEO/editor/tools/` (the panel at the side), `VIDEO/editor/over_picture/` (titles, photos and covers), `VIDEO/editor/adding/` (choosing files) | the tests of `VIDEO/editor/tests.rs` |
| TV channels (IPTV) | `VIDEO/iptv/mod.rs` (the screen), `VIDEO/iptv/fetcher.rs` (downloading a list), `crates/media-runtime/src/media/iptv/m3u.rs` (reading a list), `crates/media-runtime/src/media/iptv/provider.rs` (saved providers) | `credentialed_m3u_url_moves_to_keyring` |

### In the audio player

| What | Open | Checked by |
|---|---|---|
| The queue | `AUDIO/ui/queue_panel.rs` (the list), `AUDIO/ui/audio_shell/queue_state.rs` (what it holds) | `new_files_append_once_play_first` |
| Reading music folders | `crates/foundation/big-media-data/src/library/scanner.rs` (walks them), `AUDIO/library_scan_engine.rs` (runs it and tells the progress) | `scan_skips_deleted_songs` |
| The mix between songs (crossfade) | `AUDIO/song_mix.rs` (when and how long), `crates/media-runtime/src/player/mpv_backend/song_mix.rs` (the sound) | `mix_takes_at_most_third_of_song` |
| Where lyrics come from | `crates/foundation/big-media-data/src/library/lrclib.rs`, `AUDIO/lyrics_fetch_engine.rs` | `parse_lyrics_prefers_synced` |
| Radio and podcasts | `crates/ui/media/big-player-ui/src/radio_panel.rs`, `crates/ui/media/big-player-ui/src/podcast_panel.rs` | `parse_feed_minimal` |

### In the converters

| What | Open | Checked by |
|---|---|---|
| The audio formats | [Add an audio format](../CONTRIBUTING.md#add-an-audio-format) | `every_format_keeps_sound_tags_and_image` |
| The video formats | `crates/foundation/big-media-convert/src/video/names.rs`, `crates/foundation/big-media-convert/src/video/streams.rs` (what each file can hold) | the tests of `crates/foundation/big-media-convert/tests/video.rs` |
| The options beside the list | `crates/big-audio-converter/src/sidebar.rs`, `crates/big-video-converter/src/sidebar.rs` | `what_is_written_is_read_back` |
| The ready-made profiles (WhatsApp, YouTube…) | `crates/big-video-converter/presets/`, `crates/big-video-converter/src/presets.rs` | `bundled_presets_are_valid_and_translated` |
| The FFmpeg command of a video | `crates/foundation/big-media-convert/src/video/command.rs` | the tests of `crates/foundation/big-media-convert/tests/video.rs` |
| The progress area above the list, and its log | `crates/ui/media/big-converter-ui/src/band.rs`, `crates/ui/media/big-converter-ui/src/log.rs` | |
| The waveform where segments are marked | `crates/ui/media/big-converter-ui/src/waveform.rs` | `click_marks_above_and_only_seeks_below` |

### In every program

| What | Open | Checked by |
|---|---|---|
| A preference of the players | [Add a preference](../CONTRIBUTING.md#add-a-preference) | `settings_doc_lists_catalog` |
| A keyboard shortcut | [Add an action and its shortcut](../CONTRIBUTING.md#add-an-action-and-its-shortcut) | `every_listed_shortcut_has_target` |
| How far the arrow keys jump | `crates/ui/media/big-media-components/src/seek_bar.rs`; the labels are in `crates/media-runtime/src/playback_shortcuts.rs` | `seek_shortcuts_tell_their_seconds` |
| Playing on a TV | `crates/media-runtime/src/cast/tv.rs` (the page), `crates/media-runtime/src/cast/daemon.rs` (talks to BigNetScreen, another program, which finds the TVs) | `commands_reach_tv` |
| Recent files | `crates/app/big-media-app/src/recent_files.rs` | `damaged_history_set_aside` |
| A text on the screen or its translation | [Change a text](../CONTRIBUTING.md#change-a-text) | |
| A file kept on disk | [What is kept on disk](persistence-and-recovery.md#what-is-kept-on-disk) | |

For anything else, search for the text you see on the screen:
`rg 'Remove pauses' crates -g '*.rs'`. From a translated text, find it in the
catalog of your language in `crates/media-runtime/po/`: the `#:` line above it
names the source file and `msgid` holds the English text.

## The crates

A crate is a folder with its own `Cargo.toml`. Its `lib.rs` opens with a list of
what each file holds.

```text
crates/
├── big-video-player/       The video player and the video editor
├── big-audio-player/       The audio player
├── big-video-converter/    The video converter's window
├── big-audio-converter/    The audio converter's window
├── big-media-converter/    Converts, without a window; the windows start it
├── media-runtime/          What both players run on: mpv, TVs, IPTV, translations
├── foundation/             No crate here knows GTK
│   ├── big-media-convert/  How sound and video are converted and cut with FFmpeg
│   ├── big-media-data/     Settings, the music library, podcasts, lyrics
│   ├── big-media-engines/  File types, addresses, the radio directory, the play order
│   ├── big-audio-effects/  Equalizer, noise reduction and voice filters
│   ├── big-mpv-render/     mpv's options for each picture quality
│   └── big-media-allocator/  Makes jemalloc the allocator of the players
├── app/big-media-app/      Shortcuts, tray, media keys, recent files, dropped files
└── ui/
    ├── generic/big-media-widgets/    Widgets
    ├── media/big-media-components/   Widgets for playing
    ├── media/big-player-ui/          Panels both players show
    └── media/big-converter-ui/       What both converters show
```

Outside `crates/`: `big-audio-player/`, `big-video-player/` and
`big-media-converter/` hold the package recipes, `fuzz/` the fuzz targets,
`rules/` the project's own checks, and `third_party/relm4` a copy of Relm4 with
one repair.

A new widget goes in the first of these that may know what it needs:

| Crate | May know | Example |
|---|---|---|
| [big-gtk-kit](https://github.com/biglinux/big-gtk-kit) | GTK only; other BigLinux programs use it too | a dialog, a tooltip |
| `big-media-widgets` | GTK, not playback or settings | the editor of button places |
| `big-media-components` | playback, not settings | the seek bar |
| `big-player-ui` | settings and the music library | the radio panel |
| `big-converter-ui` | the conversion engine | the waveform |

Each may use those above it, except that `big-converter-ui` and `big-player-ui`
stay apart. None uses `media-runtime`, a player or a converter's window. `media-runtime` keeps
its threads, programs it starts and safety rules in
[its own notes](../crates/media-runtime/ARCHITECTURE.md).

Each program keeps its desktop entry, store page and icons in `resources/`. The
style sheets of the players are in their `application-assets/`.

## One program, two names

Each player and the converter of its kind are one binary. The name it is
started with chooses the first window.

| You type | What runs | From the package |
|---|---|---|
| `big-video-player` | the video player | `big-video-player` |
| `big-video-converter-gui` | the same binary, at the converter's window | `big-video-player` |
| `big-video-converter` | `big-media-converter`, which converts one video at a terminal | `big-video-player` |
| `big-audio-player` | the audio player | `big-audio-player` |
| `big-audio-converter-gui` | the same binary, at the converter's window | `big-audio-player` |
| `big-media-converter` | the program that converts for the windows | `big-media-converter` |

So `big-video-converter` is a crate (the window), a command (without a window)
and a name the package answers for. Scripts use the command, so it keeps its
name; its settings are environment variables.

Player and converter share one process, whichever opened first: a later command
goes to the running program, which reads the name in it. Each window has its
own shortcuts, its own name in the task bar
(`big_media_runtime::app::name_window`) and closes by itself. The player's style
sheet reaches every window of the program, so its rules for bare elements leave
out the converter's.

## From the player to the converter

The video player gives its converter a file with what was changed in it
(`big_video_converter::Edits`). FFmpeg crops, turns and colors by other rules
than mpv, so `VIDEO/video_shell/edits.rs` translates what the player shows.

The editor edits one video of the converter's list. It plays it with mpv, which
the converter's crate does not have, so the window lives in the player's crate
(`VIDEO/editor.rs`) and reaches the converter as `big_video_converter::Editor`:
functions that open the editor on a video of the list, open it at its start page,
and tell it how the saving goes.

Sound alone goes to the other program: `big_media_runtime::converter_handoff`
starts `big-audio-converter-gui` with the segments to keep.

## From the converter to FFmpeg

A window starts `big-media-converter --request` for each conversion
(`big_media_convert::Running`) and writes the job to it as one line of JSON. The
program answers with one line for each progress, log line and finished file. A
crash in a conversion, or the memory it takes, ends with that program and leaves
the window alone. Closing the program's standard input stops it.
