# Big Multimedia

The video and music players and converters of
[BigLinux](https://www.biglinux.com.br), built with GTK 4, libadwaita, mpv and FFmpeg.

[![License: GPL v3+](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)

![Big Video Player playing the Sintel trailer, with its header and control bar showing](docs/screenshots/video-player-main.png)

## Programs

| Program | Package | What it is for |
|---|---|---|
| [Big Video Player](crates/big-video-player/README.md) | `big-video-player` | Movies, series, streams and TV channels, with hardware decoding |
| [Big Audio Player](crates/big-audio-player/README.md) | `big-audio-player` | A music library, playlists, internet radio and podcasts |
| [Big Video Converter](crates/big-video-converter/README.md) | `big-video-player` | Converting and editing videos, one or a whole list |
| [Big Audio Converter](crates/big-audio-converter/README.md) | `big-audio-player` | Converting audio, and cutting and cleaning recordings |

![Big Audio Player with the music library on the left and its songs in the queue](docs/screenshots/audio-player-main.png)

![Big Video Converter with a list of videos and the options at the left](docs/screenshots/video-converter-main.png)

The programs share one playback engine, one conversion engine and one set of
interface components, so they look, sound and behave alike. Each one's README lists
its features and command-line options.

## Install

On BigLinux they come from the official repositories, each player with the converter
of its kind:

```sh
sudo pacman -S big-video-player big-audio-player
```

Then open any of the four from the applications menu, or open a video or a song from
the file manager.

## For developers

### Packages

Each program has its own recipe:
[`big-audio-player/PKGBUILD`](big-audio-player/PKGBUILD) and
[`big-video-player/PKGBUILD`](big-video-player/PKGBUILD), each with the
converter of its kind, and
[`big-media-converter/PKGBUILD`](big-media-converter/PKGBUILD), the program
without a window that converts for both. Build tools that
understand one package per directory, such as `gitrepo`, list them and build
the ones you choose. Inside a checkout, each recipe builds the working tree.
Each player asks for `big-media-converter`, so build and install it first:

```sh
(cd big-media-converter && makepkg -si)
cd big-video-player && makepkg -si
```

### Build from source

You need the Rust toolchain pinned in
[`rust-toolchain.toml`](rust-toolchain.toml), GTK 4.24 or newer, libadwaita
1.10 or newer, and the libmpv, SQLite, gettext and pkgconf development files.

```sh
cargo build --workspace --locked
cargo run --locked -p big-video-player -- ~/Videos/movie.mkv
cargo run --locked -p big-audio-player
```

### Change the code

- [Where things are](docs/architecture.md): from what you want to change to the
  file and its test, and what each crate holds.
- [CONTRIBUTING.md](CONTRIBUTING.md): the checks, the steps of the usual changes
  and the words the code uses.
- [docs/](docs/README.md): every other guide.

Issues and pull requests are welcome on
[GitHub](https://github.com/biglinux/big-multimedia/issues).

## License

Each crate names its license in its `Cargo.toml`. The converters and the shared
components are [MIT](LICENSE-MIT). The playback engine and the players are
[GNU General Public License v3.0 or later](LICENSE), and so are the programs that
hold the windows, because they link that engine.

## Credits

Built by the [BigLinux](https://www.biglinux.com.br) community, on the
shoulders of [mpv](https://mpv.io), [GTK](https://gtk.org),
[libadwaita](https://gnome.pages.gitlab.gnome.org/libadwaita/) and
[Relm4](https://relm4.org).

The videos in the pictures come from the trailer of
[*Sintel*](https://durian.blender.org), © Blender Foundation, licensed under
[CC BY 3.0](https://creativecommons.org/licenses/by/3.0/). The songs are
a demo library made for them.
