#!/usr/bin/env bash
# Build a pinned static x86-64 BusyBox and generate the Stage 6 ext4 fixture.
# With `--program` it builds only BusyBox.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
VERSION="1.37.0"
SHA256="3311dff32e746499f4df0d5df04d7eb396382d7e108bb9250e7b519b837043a4"
CACHE="$ROOT/build/downloads"
ARCHIVE="$CACHE/busybox-$VERSION.tar.bz2"
SOURCE="$CACHE/busybox-src-$VERSION"
OUTPUT="$ROOT/build/busybox"

mkdir -p "$CACHE"
if [[ ! -f "$ARCHIVE" ]]; then
    temporary="$ARCHIVE.part"
    rm -f "$temporary"
    # The upstream release and Ubuntu's byte-identical orig tarball are both
    # accepted; the pinned SHA-256 below is checked either way.
    downloaded=0
    for url in \
        "https://www.busybox.net/downloads/busybox-$VERSION.tar.bz2" \
        "http://archive.ubuntu.com/ubuntu/pool/main/b/busybox/busybox_$VERSION.orig.tar.bz2"; do
        if curl --fail --location --retry 2 --connect-timeout 15 --max-time 120 \
            --output "$temporary" "$url"; then
            downloaded=1
            break
        fi
    done
    if [[ "$downloaded" -ne 1 ]]; then
        printf 'Unable to download BusyBox %s from any source.\n' "$VERSION" >&2
        exit 1
    fi
    mv "$temporary" "$ARCHIVE"
fi
printf '%s  %s\n' "$SHA256" "$ARCHIVE" | sha256sum --check

rm -rf "$SOURCE"
mkdir -p "$SOURCE"
tar -xjf "$ARCHIVE" --strip-components=1 -C "$SOURCE"
(
    cd "$SOURCE"
    make defconfig
    # BusyBox 1.37.0's tc applet requires the CBQ ABI removed from recent
    # Linux headers. It isn't used by the Stage 6 shell fixture.
    sed -i -e 's/^# CONFIG_STATIC is not set$/CONFIG_STATIC=y/' \
           -e 's/^# CONFIG_INOTIFYD is not set$/CONFIG_INOTIFYD=y/' \
           -e 's/^CONFIG_TC=y$/# CONFIG_TC is not set/' .config
    make oldconfig </dev/null
    grep -qx 'CONFIG_STATIC=y' .config
    grep -qx 'CONFIG_INOTIFYD=y' .config
    jobs="${JOBS:-4}"
    if [[ ! "$jobs" =~ ^[1-9][0-9]*$ ]]; then
        printf 'JOBS must be a positive integer.\n' >&2
        exit 1
    fi
    make -j"$jobs" busybox
)

"$SOURCE/busybox" --list | grep -x 'sh' >/dev/null
"$SOURCE/busybox" --list | grep -x 'test' >/dev/null
"$SOURCE/busybox" --list | grep -x 'echo' >/dev/null
readelf -h "$SOURCE/busybox" | grep -Eq 'Class:[[:space:]]+ELF64'
readelf -h "$SOURCE/busybox" | grep -Eq 'Machine:[[:space:]]+Advanced Micro Devices X86-64'
if readelf -l "$SOURCE/busybox" | grep -q 'INTERP'; then
    printf 'BusyBox unexpectedly contains a PT_INTERP segment; static linking failed.\n' >&2
    exit 1
fi

mkdir -p "$OUTPUT"
install -m 0755 "$SOURCE/busybox" "$OUTPUT/busybox"
sha256sum "$OUTPUT/busybox"
[[ "${1:-}" != --program ]] || exit 0
"$ROOT/tools/make_busybox_ext4_fixture.sh"
printf 'BusyBox %s static fixture: %s\n' "$VERSION" "$ROOT/build/nvme-ext4-busybox.img"
