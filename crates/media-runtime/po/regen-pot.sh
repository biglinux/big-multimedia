#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Regenerate big-media-runtime.pot from every Rust source that shares the
# single `big-media-runtime` gettext domain, and POTFILES.in from the files
# xgettext took strings from.
#
# One catalog translates the whole suite: apps set `big-media-runtime` as the
# process default domain (big_media_runtime::app::boot_player), so `i18n()`/`ni18n()`
# and the components' `text()` translator resolve through it, and
# big-media-widgets' `t()` binds the same domain explicitly.
#
# Usage: ./po/regen-pot.sh   (run from anywhere; paths resolve to the workspace)
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../../.." && pwd)"

cd "$ROOT"

# Source trees that own user-visible strings in the shared domain.
SOURCES=(
	crates/media-runtime/src
	crates/big-video-player/src
	crates/big-audio-player/src
	crates/big-audio-converter/src
	crates/big-video-converter/src
	crates/foundation/big-media-convert/src
	crates/ui/generic/big-media-widgets/src
	crates/ui/media/big-media-components/src
	crates/ui/media/big-converter-ui/src
	crates/ui/media/big-player-ui/src
)

# Fail loudly if a tree is missing rather than silently dropping its strings.
for dir in "${SOURCES[@]}"; do
	if [[ ! -d "$dir" ]]; then
		echo "error: missing source tree '$dir'; run from the big-multimedia workspace" >&2
		exit 1
	fi
done

# The C collation keeps the file order, and so the POT, the same on every machine.
candidates="$(mktemp)"
trap 'rm -f "$candidates"' EXIT
find "${SOURCES[@]}" -name '*.rs' -not -path '*/target/*' | LC_ALL=C sort >"$candidates"

# File names without lines: a line reference moves on every edit of its file
# and rewrites all the catalogs.
xgettext \
	--add-location=file \
	--language=Rust \
	--keyword=i18n \
	--keyword=ni18n:1,2 \
	--keyword=pi18n:1c,2 \
	--keyword=text \
	--keyword=ptext:1c,2 \
	--keyword=t \
	--keyword=gettext_noop \
	--from-code=UTF-8 \
	--package-name=big-media-runtime \
	--package-version=0.1.0 \
	--copyright-holder="BigLinux" \
	--msgid-bugs-address="https://github.com/biglinux/big-multimedia/issues" \
	--output="$HERE/big-media-runtime.pot" \
	--directory="$ROOT" \
	--files-from="$candidates"

# The desktop entries and AppStream files are English only: the package
# builds their translated copies from this catalog (msgfmt --desktop, --xml).
# AppStream's own rules name the keywords and the developer; the older AppData
# rules gettext picks by itself do not.
METAINFO_ITS=/usr/share/gettext/its/metainfo.its
if [[ ! -f "$METAINFO_ITS" ]]; then
	echo "error: $METAINFO_ITS is missing; install appstream" >&2
	exit 1
fi
xgettext \
	--add-location=file \
	--from-code=UTF-8 \
	--join-existing \
	--output="$HERE/big-media-runtime.pot" \
	--directory="$ROOT" \
	crates/big-audio-converter/resources/applications/br.com.biglinux.audio.converter.desktop \
	crates/big-audio-converter/resources/file-managers/kio/*.desktop \
	crates/big-audio-player/resources/applications/br.com.biglinux.AudioPlayer.desktop \
	crates/big-video-converter/resources/applications/br.com.biglinux.converter.desktop \
	crates/big-video-converter/resources/file-managers/kio/big-video-converter.desktop \
	crates/big-video-player/resources/applications/br.com.biglinux.VideoPlayer.desktop
# File managers have their own formats: Nemo's is a desktop entry by another name.
xgettext \
	--add-location=file \
	--from-code=UTF-8 \
	--join-existing \
	--language=Desktop \
	--output="$HERE/big-media-runtime.pot" \
	--directory="$ROOT" \
	crates/big-audio-converter/resources/file-managers/nemo/*.nemo_action \
	crates/big-video-converter/resources/file-managers/nemo/big-video-converter.nemo_action
xgettext \
	--add-location=file \
	--from-code=UTF-8 \
	--join-existing \
	--output="$HERE/big-media-runtime.pot" \
	--directory="$ROOT" \
	crates/big-audio-converter/resources/file-managers/nautilus/big_audio_converter_extension.py \
	crates/big-video-converter/resources/file-managers/nautilus/big_video_converter_extension.py
xgettext \
	--add-location=file \
	--from-code=UTF-8 \
	--its="$METAINFO_ITS" \
	--join-existing \
	--output="$HERE/big-media-runtime.pot" \
	--directory="$ROOT" \
	crates/big-audio-converter/resources/metainfo/br.com.biglinux.audio.converter.metainfo.xml \
	crates/big-audio-player/resources/metainfo/br.com.biglinux.AudioPlayer.metainfo.xml \
	crates/big-video-converter/resources/metainfo/br.com.biglinux.converter.metainfo.xml \
	crates/big-video-player/resources/metainfo/br.com.biglinux.VideoPlayer.metainfo.xml

awk '/^#: / { for (i = 2; i <= NF; i++) print $i }' \
	"$HERE/big-media-runtime.pot" | LC_ALL=C sort -u >"$HERE/POTFILES.in"

echo "POT regenerated: $HERE/big-media-runtime.pot"
echo "Files: $(wc -l <"$HERE/POTFILES.in")  Unique msgids: $(grep -c '^msgid ' "$HERE/big-media-runtime.pot")"
