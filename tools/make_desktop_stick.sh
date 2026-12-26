#!/usr/bin/env bash
# Make the files for a USB stick that starts the desktop and leaves the computer's own disk alone:
# `make_desktop_stick.sh SYSTEM DESKTOP STICK`. SYSTEM is the file system of make_system.sh, and DESKTOP
# the program that build_desktop.sh has made. The contents of the new directory STICK go on an empty
# FAT32 stick. Needs `make native-build` and e2fsprogs.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SYSTEM="$1"
DESKTOP="$2"
STICK="$3"
# So many MiB are free for what programs write. All of the file is read into memory at the start.
FREE=1024
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
export PATH="$PATH:/usr/sbin:/sbin"

[[ -s "$ROOT/build/esp/EFI/BOOT/BOOTX64.EFI" ]] || { printf 'Run make native-build first.\n' >&2; exit 1; }
rm -rf "$STICK"
mkdir -p "$STICK"
cp -r "$ROOT/build/esp/EFI" "$STICK/"
IMAGE="$STICK/EFI/PROJECT/DISK.IMG"
cp --sparse=always "$SYSTEM" "$IMAGE"
"$ROOT/tools/put_desktop.sh" "$IMAGE" "$DESKTOP"

e2fsck -fy "$IMAGE" > "$WORK/log" 2>&1 || [[ $? -eq 1 ]] || { cat "$WORK/log" >&2; exit 1; }
resize2fs -M "$IMAGE" > "$WORK/log" 2>&1 || { cat "$WORK/log" >&2; exit 1; }
BLOCKS="$(dumpe2fs -h "$IMAGE" 2> /dev/null | sed -n 's/^Block count: *//p')"
resize2fs "$IMAGE" "$((BLOCKS * 4 + FREE * 1024))K" > "$WORK/log" 2>&1 || { cat "$WORK/log" >&2; exit 1; }
BLOCKS="$(dumpe2fs -h "$IMAGE" 2> /dev/null | sed -n 's/^Block count: *//p')"
truncate -s "$((BLOCKS * 4096))" "$IMAGE"
# FAT32 has no larger files.
(( BLOCKS < 1 << 20 )) || { printf 'The system is too large for a stick.\n' >&2; exit 1; }
printf 'Created %s, whose disk has %s MiB\n' "$STICK" "$((BLOCKS / 256))"
