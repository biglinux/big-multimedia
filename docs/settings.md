# Settings and environment

Where each player keeps its preferences, how that file is read, and the
environment variables the players read.

## The settings file

Each player has its own file:

| Player | File |
|---|---|
| Big Audio Player | `~/.config/big-audio-player/settings.conf` |
| Big Video Player | `~/.config/big-video-player/settings.conf` |

`~/.config` stands for `$XDG_CONFIG_HOME` when that is an absolute path. When
neither `XDG_CONFIG_HOME` nor `HOME` is absolute, the player keeps its settings
in memory only and reports that it cannot save them.

Close the player before you edit the file. A running player saves only the keys
it changed and keeps the rest of the file as it finds it, so an edit to a key
the player also changed is lost. A file that does not parse is never saved over.

### Format

- UTF-8 text, one `key=value` per line. Blank lines and lines that start with
  `#` are skipped.
- The key is trimmed; the value is everything after the first `=`, spaces
  included. A key holds 1 to 128 letters, digits, `-` or `_`; a value
  holds at most 65,536 bytes and no control characters.
- The whole file is at most 1 MiB and must be a regular file. It may be reached
  through a symlink: the player saves to the file the link names and keeps the
  link.
- The loader checks the keys typed in
  [`keys.rs`](../crates/foundation/big-media-data/src/settings/keys.rs): a bool is `true` or
  `false`, an integer fits 32 bits, a number is finite, and `render-mode`,
  `tv-resolution`, `noise-voice-sensitivity`, `ui-bar-names` and `ui-look` take only the
  values listed. Spaces around such a value are ignored and dropped on the next save. Other
  keys keep their value as written; a bool among them reads as `true` only
  when it is exactly `true`.
- An unknown key that follows these rules is kept, and written back on the
  next save.
- One bad line, a bad value for a known key or a key given twice rejects the
  whole file. The player then runs with the defaults, says at start and in
  Settings that the file could not be read, logs the line it refused, and
  leaves the file untouched. It reads the file again only at the next start.

On save the player rewrites the file atomically with mode 0600. It writes every
key it holds, defaults included, sorted by key; comments are not kept.

## Keys

These tables list every key in the catalog the players share
([`keys.rs`](../crates/foundation/big-media-data/src/settings/keys.rs)): its type
and the default written into a new file; a unit test keeps them equal. They list what the code reads and writes, not what each
value does on screen; the Notes column repeats only what the code states. Each
player reads the keys it uses from its own file and keeps the rest.

Restore Default Settings in the video player writes every default except the
keys in `Settings::KEPT_ON_RESTORE`
([`store.rs`](../crates/foundation/big-media-data/src/settings/store.rs)): the
library folders, keyboard shortcuts, volume, shuffle, voice and equalizer
levels, the folders the browsers left off in, the one-time playlist hint,
dialog sizes, how the editor shows photos and videos, and the library grouping
and column widths. The running player takes
the new values at once, except `render-mode`, `gpu-dumb-mode`,
`custom-mpv-options` and `audio-output`, which apply when the player reopens.

### Volume and audio output

| Key | Type | Default | Notes |
|---|---|---|---|
| `volume` | number | `1` | The video player's volume as a fraction of 100%, saved half a second after it stops changing and at close. It starts at this value, kept within 0 and `volume-max`. |
| `volume-max` | integer | `150` | Percent; the players keep it within 100 to 200. |
| `audio-volume` | integer | `100` | The audio player's volume in percent, saved and restored like `volume`. |
| `audio-output` | string | empty |  |
| `audio-channels` | string | empty |  |
| `preferred-audio-lang` | string | empty |  |
| `audio-normalize` | bool | `false` |  |
| `audio-pitch-correction` | bool | `true` |  |
| `replaygain` | string | `track` |  |
| `replaygain-preamp` | number | `0.0` |  |
| `gapless-audio` | bool | `false` |  |
| `crossfade-seconds` | integer | `0` | Seconds the end of a song plays over the start of the next in the audio player, up to 12; `0` mixes none. Above 0, mono and stereo songs play in stereo at 48 kHz; a song with more channels keeps them and is not mixed. |

### Audio effects

| Key | Type | Default | Notes |
|---|---|---|---|
| `eq-preset` | string | `flat` |  |
| `eq-bands` | string | empty | Ten gains in dB separated by `;`, 31 Hz first, each kept within ±12; a missing gain is 0. |
| `noise-strength` | number | `0.0` |  |
| `noise-model` | integer | `0` | `0` DeepFilterNet3, `1` DPDFNet-2. |
| `noise-mono` | bool | `true` | Mix every channel into one before the denoiser. |
| `noise-voice-only` | bool | `false` | Turn down, 40 dB, what the denoiser does not hear as a voice. |
| `noise-voice-sensitivity` | `1`, `2`, `3`, `4`, `5` | `3` |  |

### Playback

| Key | Type | Default | Notes |
|---|---|---|---|
| `resume-playback` | bool | `true` |  |
| `loop-mode` | string | `no` |  |
| `idle-mode` | string | `yes` |  |
| `keep-open` | string | `yes` |  |
| `keep-open-pause` | bool | `false` |  |
| `stop-screensaver` | string | `yes` |  |
| `cache` | bool | `false` |  |
| `cache-secs` | integer | `30` |  |
| `cache-pause` | bool | `true` |  |
| `cache-on-disk` | bool | `false` |  |
| `demuxer-readahead-secs` | number | `1.0` |  |
| `seekbar-thumbnail` | bool | `true` |  |
| `sleep-timer-action` | string | `pause` |  |
| `sleep-timer-minutes` | integer | `30` |  |
| `tv-resolution` | `0`, `720`, `1080`, `1440`, `2160` | `0` | Frame height sent to a TV; `0` keeps the file's own. |

### Video and rendering

| Key | Type | Default | Notes |
|---|---|---|---|
| `hwdec` | string | `auto-safe` |  |
| `deinterlace` | bool | `false` |  |
| `auto-window-resize` | bool | `true` |  |
| `render-mode` | `auto`, `gl`, `sw` | `auto` |  |
| `render-profile` | string | `default` |  |
| `gpu-dumb-mode` | bool | `false` |  |
| `custom-mpv-options` | string | empty |  |
| `glsl-shaders` | string | empty |  |
| `builtin-upscaler` | string | empty | How a video smaller than the window is enlarged: `fsr`, `ravu` or `anime`; empty is off. |
| `tone-mapping` | string | `auto` |  |
| `target-peak` | integer | `0` | Brightness of the screen in nits, 10 or more; `0` detects it. |
| `hdr-compute-peak` | bool | `false` |  |
| `gamut-mapping-mode` | string | `auto` |  |
| `icc-profile` | string | empty |  |
| `icc-intent` | integer | `0` |  |

### Subtitles

| Key | Type | Default | Notes |
|---|---|---|---|
| `preferred-sub-lang` | string | empty |  |
| `sub-auto` | string | `fuzzy` |  |
| `sub-font` | string | empty |  |
| `subtitle-font-size` | integer | `36` |  |
| `sub-bold` | bool | `false` |  |
| `sub-color` | string | `#FFFFFFFF` |  |
| `sub-border-style` | string | `outline-and-shadow` |  |
| `sub-border-size` | number | `2.5` |  |
| `sub-border-color` | string | `#FF000000` |  |
| `sub-shadow-color` | string | `#80000000` |  |
| `sub-shadow-offset` | number | `0.0` |  |
| `sub-gauss` | number | `0.0` |  |
| `sub-gray` | bool | `false` |  |
| `sub-margin-y` | integer | `22` |  |
| `sub-scale-with-window` | bool | `true` |  |
| `sub-ass-scale-with-window` | bool | `false` |  |
| `sub-filter-sdh` | bool | `false` |  |
| `sub-filter-sdh-harder` | bool | `false` |  |

### Screenshots

| Key | Type | Default | Notes |
|---|---|---|---|
| `screenshot-png-compression` | integer | `7` |  |
| `screenshot-directory` | string | empty |  |
| `screenshot-tag-colorspace` | bool | `true` |  |
| `screenshot-high-bit-depth` | bool | `true` |  |

### Playlist, library and files

| Key | Type | Default | Notes |
|---|---|---|---|
| `playlist-view` | string | `list` |  |
| `playlist-sort` | string | `name` |  |
| `playlist-sort-desc` | bool | `false` |  |
| `playlist-shuffle` | bool | `false` |  |
| `playlist-folder-recursive` | bool | `false` |  |
| `playlist-last-folder` | string | empty | The folder the video Files tab reopens at start. Empty, or a folder that no longer exists, opens the places. |
| `playlist-reorder-hint-seen` | bool | `false` | The one-time "drag to reorder" line was closed. |
| `playlist-column-widths` | string | empty |  |
| `video-library-folders` | string | empty | A JSON list; empty means Videos, Downloads and the home folder. |
| `editor-looks-closer` | bool | `false` | The editor shows the photos and videos along their time instead of on cards. |
| `files-last-dir` | string | empty |  |
| `library-grouping` | string | empty |  |
| `radio-api-servers` | string | `de2.api.radio-browser.info,nl1.api.radio-browser.info,at1.api.radio-browser.info,de1.api.radio-browser.info` | Comma-separated Radio Browser hosts; empty finds them through DNS. |

### Video player controls and colors

| Key | Type | Default | Notes |
|---|---|---|---|
| `ui-bar-layout` | `modern`, `classic` | `modern` | How the bottom bar draws its buttons: on discs together in the middle, or as plain icons with the side groups at the bar's ends, as before version 2.2.0. Settings also moves the buttons and their names to the places of the one chosen, unless they were arranged by hand. A file from before `ui-look` keeps the classic one. |
| `ui-bar-names` | `under`, `beside`, `levels`, `icons` | `under` | Where the bottom bar writes its buttons' names: under or beside the icon, only the levels of volume and speed and the word Voice beside theirs, or not at all. Where one does not fit, none shows; previous, play and next never have one. |
| `ui-bg-color` | string | `#2A2A30` | `#RRGGBB`; the default when it is not. |
| `ui-bg-opacity` | number | `0.90` |  |
| `ui-button-custom` | bool | `false` |  |
| `ui-button-radius` | integer | `18` |  |
| `ui-button-size` | integer | `36` |  |
| `ui-color-source` | string | `gradient` |  |
| `ui-controls-margin-bottom` | integer | `0` |  |
| `ui-controls-margin-side` | integer | `0` |  |
| `ui-controls-padding-bottom` | integer | `0` |  |
| `ui-controls-padding-left` | integer | `0` |  |
| `ui-controls-padding-right` | integer | `0` |  |
| `ui-controls-padding-top` | integer | `0` |  |
| `ui-controls-radius` | integer | `0` |  |
| `ui-dialog-color` | string | `#2A2A30` | `#RRGGBB`; the default when it is not. |
| `ui-font-color` | string | `#FFFFFF` | `#RRGGBB`; the default when it is not. |
| `ui-icon-color` | string | `#FFFFFF` | `#RRGGBB`; the default when it is not. |
| `ui-look` | `floating`, `bars` | `floating` | The controls over the video: islands apart from the window's edges, or bars along them, which the `ui-controls-*` keys shape. A file from before this key keeps the bars. |
| `ui-menu-opacity` | number | `0.95` |  |
| `ui-osd-shadow` | bool | `true` | Draws an outline around the bars' icons and text, so they read over bright video. Icons on a solid bar at `ui-bg-opacity` 0.7 or more go without it: it would have the bar's own color. |
| `ui-show-audio-track` | bool | `true` |  |
| `ui-show-fullscreen` | bool | `true` |  |
| `ui-show-menu` | bool | `true` | Shows the Settings button in the video header. |
| `ui-show-next` | bool | `true` |  |
| `ui-show-open` | bool | `true` | Shows the Open button in the video header while a video is open; its actions keep their shortcuts. |
| `ui-show-pin` | bool | `false` | Keeps the Keep Above button in the video header. Off, it shows only while the window stays above the others; the menu and the right click turn it on. |
| `ui-show-play` | bool | `true` |  |
| `ui-show-playlist` | bool | `true` | Shows the Videos button in the video header, which opens the panel of the playlist and the files; its shortcuts still do. |
| `ui-show-prev` | bool | `true` |  |
| `ui-show-speed` | bool | `true` |  |
| `ui-show-subtitle` | bool | `true` |  |
| `ui-show-tv` | bool | `true` |  |
| `ui-show-voice` | bool | `true` |  |
| `ui-show-volume` | bool | `true` |  |
| `ui-window-btn-custom-size` | bool | `false` |  |
| `ui-window-radius` | integer | `12` |  |
| `ui-window-radius-custom` | bool | `false` |  |
| `ui-zone-bottom-center` | string | `prev,play,next` |  |
| `ui-zone-bottom-left` | string | `volume,audio-track,voice,speed` |  |
| `ui-zone-bottom-right` | string | `tv,subtitle,fullscreen` |  |
| `ui-zone-top-left` | string | `pin,open,playlist` | The video header buttons on the left, in order, separated by commas: `pin` (Keep Above), `open`, `playlist` (Videos) and `menu` (Settings). Other names are dropped, a name given twice takes its first place, and a button neither top zone names goes to its default side. |
| `ui-zone-top-right` | string | `menu` | The video header buttons on the right, before the window controls, read as `ui-zone-top-left`. |

### Audio player appearance

| Key | Type | Default | Notes |
|---|---|---|---|
| `audio-ui-color-source` | string | `gtk-default` |  |
| `audio-ui-bg-color` | string | `#2A2A30` | `#RRGGBB`; the default when it is not. |
| `audio-ui-font-color` | string | `#FFFFFF` | `#RRGGBB`; the default when it is not. |
| `audio-ui-icon-color` | string | `#FFFFFF` | `#RRGGBB`; the default when it is not. |
| `audio-ui-dialog-color` | string | `#2A2A30` | `#RRGGBB`; the default when it is not. |
| `audio-ui-translucent` | bool | `false` | The window shows what is behind it, blurred where the compositor blurs (big-compositor, KWin). Works with every color source. |
| `audio-ui-bg-opacity` | number | `0.75` | How opaque the translucent window's background is, 0.3 to 1; read only while `audio-ui-translucent` is on. |
| `audio-high-contrast` | bool | `false` |  |
| `audio-album-art-bg` | bool | `true` |  |

### Dialog sizes

| Key | Type | Default | Notes |
|---|---|---|---|
| `preferences-window-width` | integer | `860` |  |
| `preferences-window-height` | integer | `640` |  |

### Desktop integration, shortcuts and online lookup

| Key | Type | Default | Notes |
|---|---|---|---|
| `custom-keybindings` | string | empty |  |
| `online-covers-and-lyrics` | bool | `true` | Looks up a missing cover (MusicBrainz, Cover Art Archive) and missing lyrics (LRCLIB, lyrics.ovh) by the song's artist, album and title. |
| `taskbar-progress` | bool | `true` |  |
| `tray-icon` | bool | `false` |  |

## Environment variables

| Variable | Read by | Effect |
|---|---|---|
| `BIG_MEDIA_DISABLE_GRAPHICS_OFFLOAD` | video player, when it creates the video surface | `1`, `true`, `yes` or `on` (any case) draws video through a GL area. Any other value or unset first tries GTK graphics offload, falling back to the GL area, which the proprietary NVIDIA driver always takes, since offload grows its GPU memory on each resize. Where no graphics card draws (no render node in `/dev/dri`, `LIBGL_ALWAYS_SOFTWARE=1`, `BIG_COMPOSITOR_RENDERER=2d` or the `llvmpipe` driver), mpv draws in memory instead and the processor decodes; the GL area takes over while the picture needs what only OpenGL draws: brightness and colors, sharpening, debanding, shaders, an ICC profile, a turned picture, HDR or wide colors. |
| `BIG_COMPOSITOR_RENDERER` | both programs at start, and the video player when it creates the video surface | Set by the session, not the user. `2d`, big-compositor composing in software, counts as a computer where no graphics card draws. |
| `BIG_MEDIA_FORCE_GRAPHICS_OFFLOAD` | video player, when it creates the video surface | Test switch. `1`, `true`, `yes` or `on` (any case) tries GTK graphics offload whatever `BIG_MEDIA_DISABLE_GRAPHICS_OFFLOAD` and `BIG_COMPOSITOR_RENDERER` say, also on a refused driver; the log warns when it overrides a driver's refusal. Any other value or unset changes nothing. |
| `GSK_RENDERER` | both programs, at start | GTK draws with OpenGL, or with Cairo where no graphics card draws. The audio player and its converter keep another renderer named here; the video player never does. |
| `GDK_DISABLE` | both programs, at start | `vulkan` is added to it, since opening Vulkan takes tens of MB on NVIDIA. Not added in the audio player with `GSK_RENDERER=vulkan`. |
| `LIBVA_DRIVER_NAME` | video player, at start | `nvidia` is ignored: it breaks decoding on a card of another maker, and NVIDIA cards decode without it. |
| `BIG_MEDIA_DB_APP_ID` | audio player, each time it opens the music library | Names the folder of the library database, `~/.config/<id>/library.db`. Unset or empty means `big-audio-player`. No shipped program sets it. |

To draw video through a GL area instead of graphics offload:

```sh
BIG_MEDIA_DISABLE_GRAPHICS_OFFLOAD=1 big-video-player
```
