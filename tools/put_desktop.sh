#!/usr/bin/env bash
# Put the desktop's program into a file system of make_system.sh: `put_desktop.sh IMAGE DESKTOP`. Needs e2fsprogs.
set -euo pipefail

IMAGE="$1"
DESKTOP="$2"
PLACE=/usr/bin/project-rust-desktop
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

debugfs -w -f - "$IMAGE" > "$WORK/log" 2>&1 <<ORDERS
write $DESKTOP $PLACE
set_inode_field $PLACE mode 0100755
set_inode_field $PLACE uid 0
set_inode_field $PLACE gid 0
ORDERS
# Its result does not tell whether everything worked.
debugfs -R "dump $PLACE $WORK/copy" "$IMAGE" 2>> "$WORK/log"
cmp "$DESKTOP" "$WORK/copy" || { cat "$WORK/log" >&2; exit 1; }
