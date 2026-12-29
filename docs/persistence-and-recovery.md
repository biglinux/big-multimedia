# Files, passwords and recovery

What the programs keep on disk, how they save it and what happens when a save,
the keyring or a disk fails.

## What is kept on disk

Folders are the usual ones; `XDG_CONFIG_HOME`, `XDG_STATE_HOME`,
`XDG_DATA_HOME` and `XDG_CACHE_HOME` move them.

What a person chose or made:

| File | Holds | Written by | If it cannot be read |
|---|---|---|---|
| `~/.config/big-audio-player/settings.conf`, `~/.config/big-video-player/settings.conf` | [The preferences](settings.md) | `big-media-data/src/settings/store.rs` | The player runs with the defaults, says so and leaves the file alone |
| `~/.config/big-audio-player/library.db` | The music library, its playlists and the queue (SQLite) | `big-media-data/src/db/` | The player opens without the library and saves no queue over it |
| `~/.config/big-audio-player/podcast-subscriptions.txt` | Podcast addresses | `big-media-data/src/library/podcast.rs` | Never saved over |
| `~/.config/big-video-player/iptv-providers.toml` | TV providers, without their passwords | `media-runtime/src/media/iptv/provider.rs` | Never saved over; the TV panel says so |
| `~/.config/big-video-player/iptv-favorites.json` | Starred channels | `big-video-player/src/video/ui/iptv/favorites.rs` | Never saved over |
| `~/.config/audio-converter/config.json` | The audio converter's choices | `big-converter-ui/src/settings_file.rs` | Set aside as `config.invalid.json` |
| `~/.config/big-video-converter/settings.json` | The video converter's choices | the same | Set aside as `settings.invalid.json` |
| `~/.config/big-video-converter/presets/` | Profiles a person made | `big-video-converter/src/presets.rs` | That profile is left out |
| `~/.local/state/big-video-converter/edits.json` | Videos being edited | `big-video-converter/src/kept.rs` | Set aside as `edits.invalid.json` |
| `~/.local/state/big-video-converter/unfinished.json` | Videos still to convert | `big-video-converter/src/unfinished.rs` | Set aside as `unfinished.invalid.json` |
| `~/.local/share/big-*-player/watch_later/` | Where each file stopped, written by mpv | `media-runtime/src/player/mpv_backend/backend/init_options.rs` | The file starts from the beginning |

"Never saved over" holds until the player starts again and reads the file.

Recent files are in `~/.local/state/big-media-runtime/`, `recent-audio.jsonl` and
`recent-video.jsonl` (`big-media-app/src/recent_files.rs`); a damaged one is set
aside as `recent-video.invalid.jsonl` and a new list begins.

What the programs can make again is under `~/.cache/big-video-player`,
`~/.cache/big-audio-player` and `~/.cache/big-video-converter`: thumbnails, what
ffprobe said of each file (`metadata_cache.json`), TV lists and logos, station
icons, cover art shown by the desktop and the titles drawn over videos. Deleting
a cache only costs the time to make it again.

## How a save works

- A save runs on a worker, never on the thread that draws the window. One worker
  writes small files in turn, with up to 64 waiting; another talks to the
  keyring, with up to 8 (`big_media_data::background`). A save that was accepted
  runs even when the window that asked for it closes.
- A file is replaced whole, by an atomic rename. It is not forced to the disk
  (`fsync`): losing the last seconds of player state in a power cut is
  acceptable, a wait at every change is not.
- A failed save stays failed on screen. Settings show a banner with Retry Saving,
  and the TV provider and channel lists show a line with Retry saving.
- A newer change made while an older one is being saved is still marked as not
  saved.
- A document the person exports goes to a file of its own first and never replaces
  one that exists.

The settings use `big_media_data::settings`; other small files use
`big_media_data::deferred::Document`, which remembers the bytes it read.

### When another program changed the file

- `settings.conf`, TV providers and TV favorites are merged: the save keeps the
  outside change and writes only what this player changed. The save is refused
  when the file does not parse at that moment or the result is too large; Retry
  works once the file is repaired.
- Podcast subscriptions are refused. Retry never overwrites the outside change:
  restart the player to load it. Edits that were not saved are lost.

## Passwords

TV providers keep their secret in the desktop's keyring through `secret-tool`,
from libsecret (`media-runtime/src/media/iptv/keyring.rs`).

- The secret is the password of an Xtream account, or the whole address of an M3U
  list when the address shows credentials: in the query, before the `@`, or in a
  path such as `/playlist/USER/PASS/m3u_plus` and `/live/USER/PASS/7.ts`
  (`big_media_engines::url::redact_url`).
- `iptv-providers.toml` holds only the random `secret_id` of the keyring item and,
  for an M3U list, the address with the credentials hidden.
- The provider is saved only after the keyring accepted the secret. A keyring that
  is missing, locked, denied, cancelled or slow is an error; nothing is ever saved
  as plain text instead.
- The secret goes to `secret-tool` on its standard input, never on the command
  line, and holds at most 7,900 bytes: the program reads 8,192 at a time.
- `secret-tool` ends the same way for a missing item and for a locked keyring, so
  the message asks to unlock the keyring and try again in both cases.
- Replacing or removing a provider deletes the old item after the list is saved. A
  failed delete is shown and not tried again by itself.

An older file with a plain password is moved to the keyring when the player
starts, when the TV panel reloads and when its provider editor closes. The panel
says a password is in plain text until the new file is written. Two windows that
move the same password at once list the provider twice.

### What counts as a secret address

The check goes by the shape of the address, so it errs in both directions:

- A public list shaped like `/playlist/br/news/m3u` or `/live/hd/main/1080.m3u8`
  counts as secret: it needs the keyring, is not cached, and its channel is
  neither starred nor listed.
- A panel's bare `/USER/PASS/7` looks like any other path and counts as public.

A provider's address must start with `http://` or `https://`. A new Xtream server
address with a login of its own is refused, since neither the form nor the keyring
has a place for it; one from an older file works, uncached, and the list says so.
An address that shows `***` with no keyring item behind it must be typed again.

### Where the credentials of a channel go

The address that plays carries the account's credentials. Only mpv gets it
(`big-video-player/src/video/ui/video_shell/stored_urls.rs`):

- The playlist shows, and Save writes, the address with `/{credentials}/` in their
  place.
- A channel whose address may repeat the secret in another form plays without
  entering the playlist, and Media Information leaves its address out.
- mpv tries an address it cannot open with yt-dlp, whose command line other
  programs can read. It skips yt-dlp for an address with credentials.
- Opening a saved playlist puts the credentials back from the provider on the same
  server, never from another. Without one, or with a locked keyring, the playlist
  does not open and the player says why.
- A saved playlist's bare `/USER/PASS/7` entries are recognized only for the entry
  it opens with.
- Recent files never hold a stream.

## The music library

### Reading folders

- At most two scans run at once. Cancelling, or closing the window, stops a scan at
  the next file.
- Songs enter the database 64 at a time, and tags are read outside those writes.
  What was already added stays when a scan fails or is cancelled, and the progress
  counts only songs that were added.
- A file whose name is not UTF-8 is added by its `file://` address.
- A playlist file is read whole before the database is touched, and each playlist
  is created complete or not at all. A read error never empties a queue or a list.

### Removing files that are gone

Review Unavailable Files, in the Music Folders dialog (Ctrl+O), lists songs whose
files are missing, up to 100 on a page.

- Only a file that does not exist can be chosen. One on a disk that refuses access
  or on another computer is shown and stays. Nothing is chosen beforehand.
- The dialog says which ratings, playlists and queue entries a removal affects, and
  Cancel is the default.
- The removal looks at each file, and at the song's rating and playlists, once more
  inside the transaction. Any difference cancels all of it.
- It deletes records, never media files, and never touches the queue that plays. A
  queue saved by an older version, and not changed since, loses the song; any other
  keeps it by its path. While the queue has a change that is not saved, removal is
  refused.
- When the database does not say whether the removal was written, the dialog asks
  the person to check again. A file can still come back between the last look and
  the removal.

## Closing

Closing a window, and suspending or shutting down from the player, wait for saves,
exports, scans, episode downloads and tag edits. A dialog tells of the wait and can
keep the window open or cancel the downloads.

A change that could not be saved needs an answer: Keep Open is the default, and
closing anyway does not mark it as saved. Without a window to ask in, the suspend or
shutdown is refused.

A killed program, a crash and a power cut lose what was not saved yet. A program
that opens the players' windows as its own must wait the same way
(`media-runtime/src/saving.rs`).
