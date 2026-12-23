# Persistence, credentials and recoverable operations

## Owners and thread boundaries

`big_media_data::background` has a bounded, serial lane for short disk transactions
(64 queued tasks) and a separate serial service lane for keyring access (8
tasks). Admission uses `try_send`. A widget disappearing does not discard an admitted write. GTK
objects never enter the worker closure; completions use weak widget references.
The existing `Settings` store snapshots its in-memory state under a short lock,
then releases it before filesystem operations. A separate disk lock serializes
transactions. A newer local generation is never cleared by an older completion.

Independent JSON state uses `deferred::Document` with the exact bytes it loaded.
The same cooperating-writer lock covers compare and publication. Saves replace
the file atomically and are not fsynced: losing the last seconds of player state
to a power cut is acceptable, a sync per edit is not. Invalid source, external
conflict and disk errors remain observable states. A failed save is not made
successful merely because the worker finished.

When another window or program changed a file since it was loaded, the next save
or Retry does what its store allows:

- `settings.conf`, IPTV providers and IPTV favorites merge. The save keeps the
  outside change and writes over it only the keys, providers or favorites this
  player changed. A file that does not parse at that moment, or a merge over the
  store's limit, refuses the save; Retry works once the file is repaired.
- Podcast subscriptions refuse. Retry never overwrites the outside change:
  restart the player to load it; edits that were not saved are lost.

A file refused when the player loaded it is never saved over, whichever store it
belongs to, until a restart reads it again. The TV panel says so when it is the
provider list.

Preferences pages show a banner with Retry Saving only when a settings write
failed, and one without it when the settings file was refused at start. The IPTV provider and channel lists show a status line (saved, saving or
failed) with Retry saving. Main-store settings, generic JSON state, IPTV provider
state, favorites, recents and playlist exports write to disk outside the GTK
callback. Snapshot construction and widget updates stay on GTK. Initial loading
and media streaming do not go through these lanes. User document exports use
staged no-replace publication rather than a universal private-mode overwrite
policy.

Normal window closing and requested quit/suspend/poweroff drain admitted jobs.
Scans own a drain guard until terminal completion, not merely until the UI
requests cancellation. Episode downloads, waiting ones included, and tag saves
hold the close too; the dialog that tells of the wait can cancel the downloads,
since they may take long. Forced termination, kernel calls stuck in I/O, a panic
(it ends the program) and power loss are not successful-save guarantees. Hosts bypassing these window/
quit paths must honor the same drain contract. Error states remain errors.

## Secret Service

The bridge uses the system `secret-tool` from libsecret on a service worker.
Nothing is installed automatically. The default persistent collection is used;
locked/unavailable/denied/cancelled/timeout is an error, never permission to save
plaintext. `secret-tool` cannot reliably distinguish a missing item from a locked
or failed lookup by exit code alone. Helper output/error is never logged, and the
secret goes on stdin, not argv or lookup attributes. Payload is capped at 7,900
UTF-8 bytes, below the helper's current 8,192-byte input buffer.

IPTV providers keep their secret there: the Xtream password, or the whole M3U
URL when `big_media_engines::url::redact_url` would change it: credentials in
the query or userinfo, or in a panel's path (`/playlist/USER/PASS/m3u_plus`,
`/live/USER/PASS/7.ts` and its `movie`, `series` and `timeshift` forms). The
check goes by shape. A panel's bare `/USER/PASS/7` looks like any other path and
counts as public; public addresses of the same shape, such as
`/playlist/br/news/m3u` or `/live/hd/main/1080.m3u8`, count as secret, so such a
list needs the keyring and is not cached, and such a channel is neither starred
nor listed. `iptv-providers.toml` holds the item's random 128-bit `secret_id`
and, for an M3U URL, its redacted form. Saving the provider form stores the item
first and adds the provider only after the keyring accepts it; a refusal keeps
the form open with the reason. A file that still holds a plain password is moved
into the keyring when the player starts, the TV panel reloads or its provider
editor closes, and rewritten only for providers nobody edited meanwhile. Until the file without
it is written, the panel says a password is still in plain text. Two windows
that move the same password at once list the provider twice, since the file
cannot tell that from a password typed anew. A server or list address must be a
full `http://` or `https://` one. A new Xtream server address with a login of
its own is refused, since neither the keyring nor the form has a place for it;
one from an older file keeps working, uncached, and the provider list says so.
An address that shows `***` with no keyring item behind it must be typed again.
Replacing or removing a secret deletes the old item after the provider list is
updated; a failed delete is shown, never retried silently. Played channel URLs
carry the Xtream credentials. The playlist sidebar, whose Save writes a file,
lists a channel by its stored URL, with `/{credentials}/` in their place, and
only mpv gets the played URL. A channel whose URL may repeat the provider's
secret in another form (an M3U URL with credentials, or a list cached with them)
plays without entering the sidebar, and Media Information leaves its address
out. mpv tries an address it cannot open with yt-dlp, whose command line other
programs can read, so it skips yt-dlp for a panel channel with no public
address, for a path in a shape above and for an address with userinfo, a
password or a token in it. A saved playlist's bare `/USER/PASS/7` entries, after
the one it opens with, are not recognized. Opening a saved playlist puts the
credentials back from the Xtream provider whose server the channel is on, never
another; when none is, or the keyring keeps the password, the playlist does not
open and the player says why. Recent files never take a stream.

## Unavailable files and scanning

Review Unavailable Files, in the Music Folders dialog (Ctrl+O), scans a fixed ID snapshot in bounded
pages: at most 2,048 examined records and 100 review entries per page. New imports
are included only after Restart Review. Only NotFound entries are selectable;
permission failures, nonregular paths and remote items are shown but not removable.
There is no automatic selection. The dialog shows ratings/playlist impact and
which records are in the saved playback queue, asks for confirmation with Cancel
as default, and rechecks the filesystem plus the exact row and playlist/queue
relations inside the removal transaction.

Removal deletes only selected database records/links, never media files and never
the current in-memory playback queue. A record in the queue can be removed: the
saved queue keeps the song by its path, without its rating or library record. Only
a queue that an older version saved, and that has not changed since, loses the
song. Removal is refused while the queue in use has a change that is not saved
yet.

A restored file, altered rating/relation, cancellation or query error cancels the
selection before commit. An ambiguous commit result is reported as unconfirmed and
requires checking again. A filesystem can change after the final check; this is
not an atomic transaction spanning SQLite and removable devices.

At most two scans are admitted globally. Directory iteration, DB-lock waits and
metadata/album-art probes check cancellation. Probes have supervised deadlines;
metadata reads occur outside short 64-record write batches. Earlier committed
batches survive a later failure/cancellation and progress counts only confirmed
imports. Closing the scan dialog or owning shell requests cancellation. Failed
or cancelled work is not a completed scan. A file
whose name is not UTF-8 is imported under its `file://` address.

Playlist file imports are bounded and parsed before locking the DB, create each
playlist atomically, and report partial folder imports. Read errors do not replace
existing queues/dialog data with empty lists. Confirmed document exports are
staged and never overwrite a chosen existing file.

## Close and system-action confirmation

Normal close drains admitted writes, exports and scans without blocking GTK. A
progress dialog allows the user to keep the window open; that choice does not
cancel operations. After work ends, the live weak registry of settings and
independent documents is checked. Failed or unconfirmed local edits require an
explicit decision: **Keep open** is the default; continuing without saved changes
does not mark any document durable. When no confirmation window exists, a system
action is refused instead of silently discarding pending state. Forced process
termination and a host that bypasses these hooks remain outside the guarantee.

## Tests

The Rust tests for deferred state and unavailable records run with
`cargo test`. They cover no GTK appearance, keyring or cast receiver behavior.
