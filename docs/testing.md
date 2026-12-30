# Testing

`cargo nextest run --workspace --locked` runs every test that needs no window, no
sound and no service. The rest are marked `#[ignore]` with what they need; this
page sets that up. `.config/nextest.toml` ends a test that takes over two minutes.

## Tests that open windows

They need a Wayland display. Run them in an isolated session, a headless
compositor such as `kwin_wayland --virtual` with its own D-Bus session bus, so no
window reaches your desktop. They open the settings, library and cache of
whatever home they get, so point `HOME` and the XDG directories at a scratch
directory and keep cargo's own:

```sh
scratch="$(mktemp -d)"
mkdir "$scratch/home"
isolated_home=(
	CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
	HOME="$scratch/home" XDG_CONFIG_HOME="$scratch/config" XDG_DATA_HOME="$scratch/data"
	XDG_CACHE_HOME="$scratch/cache" XDG_STATE_HOME="$scratch/state"
	BIG_MEDIA_TEST_HOME_ISOLATED=1
)
env "${isolated_home[@]}" cargo nextest run --locked -p big-video-converter --run-ignored all -j 1
```

Give the crate you changed after `-p`: `big-video-player`, `big-audio-player`,
`big-audio-converter`, `big-player-ui --features audio-panels` and the others work
the same way. `-j 1` runs one test at a time. The audio player needs it: two of its
tests at once ask the session for the same application name, and one crashes. Add
the name of a test to run only that one.

The converters' tests run the installed FFmpeg on media they make themselves.

## Sound server and TV daemon

Two runtime tests need services of their own. Never run them in your desktop
session: they must not reach your sound devices or your session bus. Both use
`isolated_home` from above and a bus whose only activatable service is the one
in `$scratch/services`:

```sh
mkdir "$scratch/services"
cat >"$scratch/bus.conf" <<EOF
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:dir=$scratch</listen>
  <auth>EXTERNAL</auth>
  <servicedir>$scratch/services</servicedir>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
EOF
```

`native_sound_server_volume_tracks_external_changes` plays through mpv's
`pulse` and `pipewire` outputs and changes the stream with `pactl`; it needs
FFmpeg. It runs against a private PipeWire, WirePlumber and pipewire-pulse
under a scratch `XDG_RUNTIME_DIR`. WirePlumber's `policy` profile loads no
ALSA, Bluetooth or camera monitor, so the only sink is a null sink; the script
stops before the test when `pactl` sees any other sink:

```sh
mkdir -m 700 "$scratch/runtime"
mkdir -p "$scratch/config/pipewire/pipewire.conf.d"
cat >"$scratch/config/pipewire/pipewire.conf.d/null-sink.conf" <<'EOF'
context.objects = [
    { factory = adapter
        args = {
            factory.name = support.null-audio-sink
            node.name = test-null-sink
            media.class = Audio/Sink
            audio.position = [ FL FR ]
            monitor.channel-volumes = true
        }
    }
]
EOF
cat >"$scratch/audio.sh" <<'EOF'
pipewire &
wireplumber --profile policy &
pipewire-pulse &
trap 'kill $(jobs -p)' EXIT
for _ in {1..50}; do pactl info >/dev/null 2>&1 && break; sleep 0.2; done
pactl list short sinks |
	awk '$2 != "test-null-sink" && $2 != "auto_null" { bad = 1 } END { exit bad || NR == 0 }'
BIG_MEDIA_TEST_AUDIO_ISOLATED=1 cargo test --locked -p big-media-runtime --all-features \
	--lib native_sound_server_volume_tracks_external_changes -- --ignored
EOF
env -u PULSE_SERVER -u PIPEWIRE_REMOTE -u DISPLAY -u WAYLAND_DISPLAY "${isolated_home[@]}" \
	XDG_RUNTIME_DIR="$scratch/runtime" PIPEWIRE_RUNTIME_DIR="$scratch/runtime" \
	dbus-run-session --config-file "$scratch/bus.conf" -- bash -e "$scratch/audio.sh"
```

`daemon_exposes_player_contract` checks that D-Bus activates the BigNetScreen
daemon you name, not the installed one. Set `daemon` to the absolute path of a
`bignetscreend` build, without spaces, and give the bus a service file for it:

```sh
daemon=/path/to/bignetscreend
cat >"$scratch/services/br.com.biglinux.BigNetScreen.Service.service" <<EOF
[D-BUS Service]
Name=br.com.biglinux.BigNetScreen.Service
Exec=$daemon
EOF
env "${isolated_home[@]}" BIG_MEDIA_TEST_BNS_DAEMON="$daemon" \
	dbus-run-session --config-file "$scratch/bus.conf" -- \
	cargo test --locked -p big-media-runtime --all-features --lib daemon_exposes_player_contract -- --ignored
```

## Tray and media keys

The tray icon and MPRIS instance-name tests play the other side of the
bus on a session bus of their own, one at a time because each drives the default
main context:

```sh
dbus-run-session -- cargo test --locked -p big-media-app -- --ignored --test-threads=1
```

## Keyring

`secret_service_round_trip` stores, reads and deletes an item through
`secret-tool`. It runs against a throwaway GNOME Keyring in the scratch home,
on a bus with no activatable services, so your keyring is never reached.
`SECRET_SERVICE_BUS_NAME` would point libsecret at another service, and an
empty password creates no login keyring, so the script gives it one:

```sh
mkdir -p -m 700 "$scratch/runtime"
cat >"$scratch/keyring.sh" <<'EOF'
printf throwaway | gnome-keyring-daemon --replace --unlock --components=secrets >/dev/null
sleep 1
BIG_MEDIA_TEST_KEYRING_ISOLATED=1 cargo test --locked -p big-media-runtime --all-features --lib secret_service_round_trip -- --ignored
EOF
env -u SECRET_SERVICE_BUS_NAME -u DISPLAY -u WAYLAND_DISPLAY "${isolated_home[@]}" \
	XDG_RUNTIME_DIR="$scratch/runtime" \
	dbus-run-session --config-file "$scratch/bus.conf" -- bash -e "$scratch/keyring.sh"
```

## Trash

`undo_restores_latest_trashing` trashes and restores through GVfs, which
must see the scratch home instead of your trash, so the bus activates only
GVfs:

```sh
mkdir -p -m 700 "$scratch/runtime"
ln -s /usr/share/dbus-1/services/org.gtk.vfs.*.service "$scratch/services/"
env -u DISPLAY -u WAYLAND_DISPLAY "${isolated_home[@]}" XDG_RUNTIME_DIR="$scratch/runtime" \
	dbus-run-session --config-file "$scratch/bus.conf" -- \
	cargo test --locked -p big-media-runtime --all-features --lib undo_restores_latest_trashing -- --ignored
```

## FAT and exFAT drives

FAT and exFAT refuse hard links, so `StagedFile::publish` falls back to a
no-replace rename there. `fat_publish_without_hard_links` checks that against a
real mount and fails unless `BIG_MEDIA_FAT_DIR` names a directory on vfat or
exfat. A memory stick mounted with `udisksctl mount -b DEVICE` will do; make an
empty directory on it for the run and remove it afterwards. The video move and
podcast download tests write under `TMPDIR`, so the same directory runs them on
that filesystem; the FIFO test is skipped because FAT has no FIFOs:

```sh
dir=/run/media/$USER/LABEL/big-multimedia-test
BIG_MEDIA_FAT_DIR="$dir" cargo test --locked -p big-media-data --lib fat_publish_without_hard_links -- --ignored
TMPDIR="$dir" cargo test --locked -p big-video-player --lib fileops -- --skip cross_device_move_hides_partial_copies
TMPDIR="$dir" cargo test --locked -p big-player-ui --features audio-panels --lib downloads_publish_only_complete_files
```

## Fuzzing

`fuzz/` holds cargo-fuzz targets for the parsers that read bytes from the
network or from files other programs write: podcast feeds, Radio Browser
replies, IPTV lists, playlist files, MP4 and Matroska durations, Matroska
chapters and URLs; curl's headers are read, and fuzzed, in big-gtk-kit's
`big-os-kit`. Each target asserts the parser's contract, not only that it
survives. The package stays out of the workspace because libFuzzer needs
nightly; it reaches private parsers through `fuzz_*` functions that exist only
under `cfg(fuzzing)`.
Campaigns run by hand, never in the per-commit gate:

```sh
cd fuzz
cargo +nightly fuzz run -O podcast_feed corpus/podcast_feed seeds/podcast_feed -- -max_total_time=3600
```

`seeds/` holds small reviewed inputs; the grown corpus and crashes stay
untracked. A crash becomes a named test with the minimized input in the
parser's own crate, so the fix stays proved without the fuzzer.

## Measuring leaks

`scripts/leak-surfaces/video.toml` opens and closes the video player's dialogs
through AT-SPI actions, and big-gtk-kit's sweep fails on GObjects retained per
cycle. Run it from a big-gtk-kit checkout, in its isolated accessible session,
after building the player:

```sh
cargo build --locked -p big-video-player
KIT=../big-gtk-kit
"$KIT"/tools/headless-gate.sh --accessible python3 "$KIT"/tools/sweep/leak_sweep.py scripts/leak-surfaces/video.toml
```

`app-action` steps check that the action opens a new accessible surface. The
breakpoint allowance in `video.toml` covers the libadwaita defect only; never
widen it to hide retained dialog controls.

`relation_probe` and `component_probe` in `big-media-widgets` are 5/25-cycle
heaptrack workloads. Build them with
`CARGO_PROFILE_RELEASE_DEBUG=true CARGO_PROFILE_RELEASE_STRIP=false` and run
`heaptrack --record-only` inside the isolated session. The players export
jemalloc, which bypasses heaptrack's preload: a capture with zero allocation
calls is invalid. Attribute allocations with a separate build that leaves
`big-media-allocator` out of the players, and measure real memory and CPU with the
production allocator.
