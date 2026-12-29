# Contributing

[Where things are](docs/architecture.md) tells which file to open for what you
want to change. This page has how to build and check a change, the steps of the
usual ones, the words the code uses and the rules it follows.

## Build and check

The toolchain is pinned in `rust-toolchain.toml`. Native dependencies: GTK 4.24,
libadwaita 1.10, libmpv and SQLite development files. The tests also run FFmpeg.

```sh
cargo build --workspace --locked
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo clippy -p big-audio-player --all-targets --locked -- -D warnings
cargo nextest run --workspace --locked
ast-grep scan
```

The second Clippy run builds the audio player as its package does, without the
`video` feature that a workspace build turns on for every crate.

The converters start `big-media-converter`, which they look for beside their own
binary: build the workspace, not only the player.

Tests that open windows, play sound or use the keyring are skipped here.
[Testing](docs/testing.md) runs them without reaching your desktop.

After changing the revision of big-gtk-kit, run its `scripts/kit_revision.py --check`
from this repository's root: every manifest and lockfile, `fuzz/` included, must
name the same one.

Open a pull request against `main`.

### Report a security problem

Do not open a public issue for it. Use **Report a vulnerability** in the Security
tab of the repository on GitHub, which only the maintainers read.

## The usual changes

### Add a preference

1. Name the key with its type and default in
   `crates/foundation/big-media-data/src/settings/keys.rs`.
2. Add its row to the tables of `docs/settings.md`.
3. Add its row to a page: `crates/big-video-player/src/video/ui/preferences/` or
   `crates/big-audio-player/src/audio/preferences.rs`. `add_switch_row` and the
   others in `big_player_ui::preference_rows` show the saved value and save the new
   one.
4. Apply it when the row changes, and when the player starts: in
   `apply_saved_preferences`
   (`crates/big-video-player/src/video/ui/preferences/mod.rs`) or in
   `crates/big-audio-player/src/audio/ui/audio_shell/engine.rs`.

`cargo nextest run -p big-media-data settings` fails while `docs/settings.md` and
the key disagree.

### Add an audio format

1. Add it to `Format` in `crates/foundation/big-media-convert/src/job.rs`. The
   compiler then points at each place that must know it, FFmpeg's arguments in
   `crates/foundation/big-media-convert/src/encoding.rs` first.
2. Add it to `FORMATS` in `crates/big-audio-converter/src/choices.rs`, with the name
   the settings file keeps, and to the list of texts in
   `crates/big-audio-converter/src/sidebar.rs`, in the same order.
3. Add it to `every_format_keeps_sound_tags_and_image` in
   `crates/foundation/big-media-convert/tests/conversion.rs`.

### Add an action and its shortcut

1. Add an entry with the action, its name and its key to `SHORTCUTS` in
   `crates/big-video-player/src/video/keybindings.rs` or
   `crates/big-audio-player/src/audio/keybindings.rs`. An action both players have
   goes in `crates/media-runtime/src/playback_shortcuts.rs`.
2. Say what it does in `dispatch_video_shortcut` of
   `crates/big-video-player/src/video/ui/video_shell/keyboard.rs`, or in `dispatch`
   of `crates/big-audio-player/src/audio/ui/audio_shell/keyboard.rs`.

The shortcuts dialog lists it by itself. `every_listed_shortcut_has_target` fails
while step 2 is missing.

### Change a text

For a wrong translation, correct its `msgstr` in `crates/media-runtime/po/` and run
the `msgfmt` line below. For the English text:

1. Change the English text in the code, inside `i18n("…")`.
2. Run `crates/media-runtime/po/regen-pot.sh`.
3. Bring the change to the catalogs and translate those you can:

   ```sh
   cd crates/media-runtime/po
   for catalog in *.po; do
   	msgmerge --quiet --update --backup=none --add-location=file "$catalog" big-media-runtime.pot
   	msgfmt --check --output-file=/dev/null "$catalog"
   done
   ```

One catalog serves all the programs. `po/glossary/` has, for each language, the
words already chosen: term, translation and where it comes from. Use them, so one
thing keeps one name. The desktop entries and store pages hold English only: the
packages build their translations from the same catalogs.

The words the programs show, in English and Brazilian Portuguese, are shared with
the other BigLinux programs and kept in the "Words on screen" tables of
bigdesktop's `docs/reference/glossary.md`. A concept missing there is added there
first.

English text follows the GNOME HIG: header capitalization ("Add to Playlist") for
titles, headings, buttons, switches and menu items; sentence case for descriptions,
messages, and the labels of fields, sliders and lists. The translations keep their
own language's rule; pt_BR capitalizes only the first word.

## Words in the code

| Word | Means |
|---|---|
| segment | a stretch of a recording a person marked. The screen, the command line and new code say segment; `Cut` and `parts` are its older names, kept in types and saved files |
| part | one of the files a long video is split into |
| queue | what plays now, in the audio player; the files to convert, in a converter |
| playlist | a saved list of songs or videos; in the video player, also the list that plays |
| shell | the component that owns a player's window (`audio_shell`, `video_shell`) and joins its panels |
| panel | a page beside or over the content |
| card | a small window that opens beside a button or a row |
| tray | in the video player, the area under the picture where segments are marked; elsewhere the icon of the notification area |
| band | the area above a converter's list that shows how the conversion goes |
| kit | big-gtk-kit |

Two marks appear in comments. `Guards:` over a test says what breaks for a person if
the test goes, so nobody removes it as redundant. `kept:` says why something that
looks like a copy or a shortcut stays as it is.

## Rules the checks enforce

- `clippy.toml` bans GTK, libadwaita and gtk-rs calls that leak or misbehave, each
  with its replacement. [Native library limits](docs/native-library-limits.md)
  tells the defect behind each.
- `rules/` holds the project's own checks, run by `ast-grep scan`. The `message` of
  each names the function that already does the thing: read it before writing
  another.
- A program is started with a list of arguments, never through a shell.
- An address from a feed, a TV list or a playlist is checked with
  `big_media_engines::url`. mpv's own guard against unsafe playlist entries does not
  cover what a program loads. FFmpeg and ffprobe open a local file with
  `LOCAL_INPUT_PROTOCOLS`, so a crafted file cannot make them read an address.
- Disk, network and FFmpeg never run on the thread that draws the window. Use
  `big_relm4_components::task::spawn_blocking_result`.

## Resource lifetimes

A closed widget must be released, and every timer it started removed. A closure
that holds its own widget is the usual mistake: the widget then keeps itself alive.

- A closure connected to a widget holds that widget, and what owns it, weakly, or
  takes it from the signal's argument.
- A closure shared by several widgets holds each of them weakly.
- A timer or a network answer may arrive after the panel closed: send it with the
  fallible `input_sender().send`, and remove the timer when the panel goes.
- A popover, a style sheet and a hidden window belong to GTK too, and stay until
  someone releases them.

[Releasing widgets](docs/widget-lifetimes.md) has each case with the test that
checks it.
