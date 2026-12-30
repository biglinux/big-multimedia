# Documentation

Guides for people who run, configure or change the Big Multimedia programs.

## Using the programs

- Command-line options: [Big Video Player](../crates/big-video-player/README.md#command-line),
  [Big Audio Player](../crates/big-audio-player/README.md#command-line),
  [Big Video Converter](../crates/big-video-converter/README.md#at-a-terminal) and
  [Big Audio Converter](../crates/big-audio-converter/README.md).
- [Settings and environment](settings.md): `settings.conf` of the players, every key
  with its default, and the environment variables.
- [What is kept on disk](persistence-and-recovery.md#what-is-kept-on-disk): each file,
  and what happens when it is damaged.

## Changing the code

- [Where things are](architecture.md): from what you want to change to its file. Start
  here.
- [CONTRIBUTING](../CONTRIBUTING.md): checks, the steps of the usual changes, the words
  the code uses.
- [Testing](testing.md): tests that need a window, sound, a keyring or a drive; fuzzing
  and leaks.
- [Files, passwords and recovery](persistence-and-recovery.md): how saves, the keyring
  and library scans behave when something fails.
- [Releasing widgets](widget-lifetimes.md): what keeps a closed widget in memory.
- [Native library limits](native-library-limits.md): GTK and libadwaita defects, and
  the `clippy.toml` bans that keep them out.
- [How the runtime works](../crates/media-runtime/ARCHITECTURE.md): its threads, the
  programs it starts and its safety rules.

`screenshots/` holds the images the READMEs show.
