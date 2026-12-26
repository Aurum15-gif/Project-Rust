#!/usr/bin/env bash
# Make the files for a USB stick that installs a system: `make_install_stick.sh SYSTEM STICK [DESKTOP]`.
# SYSTEM is an ext4 file system, which gets the program DESKTOP of build_desktop.sh. Copied to an empty FAT32 stick, the contents of the new directory
# STICK start Project Rust with its disk in memory, and the installer. Needs
# `make native-build`, `tools/build_busybox_fixture.sh --program`, e2fsprogs, gzip and rustc.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SYSTEM="$1"
STICK="$2"
DESKTOP="${3:-}"
LIBRARIES="lib/x86_64-linux-gnu"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

for file in build/esp/EFI/BOOT/BOOTX64.EFI build/busybox/busybox; do
    [[ -s "$ROOT/$file" ]] || { printf 'Missing %s; run make native-build and tools/build_busybox_fixture.sh --program first.\n' "$file" >&2; exit 1; }
done

DISK="$WORK/disk"
mkdir -p "$DISK"/{bin,dev,lib64,proc,tmp} "$DISK/$LIBRARIES"
cp "$ROOT/build/busybox/busybox" "$DISK/bin/"
for name in sh zcat; do
    ln -s busybox "$DISK/bin/$name"
done
rustc --edition=2021 -O -Dwarnings -Ctarget-feature=+crt-static -Crelocation-model=static \
    "$ROOT/installer/main.rs" -o "$DISK/bin/installer"
RESIZER="$(PATH="$PATH:/usr/sbin:/sbin" command -v resize2fs)"
cp -L "$RESIZER" "$DISK/bin/resize2fs"
ldd "$RESIZER" | sed -n 's/.* => \(\/[^ ]*\) .*/\1/p' | xargs -I{} cp -L {} "$DISK/$LIBRARIES/"
cp -L /lib64/ld-linux-x86-64.so.2 "$DISK/lib64/"
cp -r "$ROOT/build/esp/EFI" "$DISK/"

# The room that a file system keeps for growing ends at 1024 times its size. Without it there is
# no such end.
cp --sparse=always "$SYSTEM" "$WORK/system"
[[ -z "$DESKTOP" ]] || "$ROOT/tools/put_desktop.sh" "$WORK/system" "$DESKTOP"
tune2fs -O ^resize_inode "$WORK/system" > "$WORK/log"
e2fsck -fy "$WORK/system" >> "$WORK/log" 2>&1 || [[ $? -eq 1 ]] || { cat "$WORK/log" >&2; exit 1; }
gzip -n < "$WORK/system" > "$DISK/system.gz"

cat > "$DISK/init" <<'SCRIPT'
#!/bin/sh
export PATH=/bin
echo
if installer /dev/nvme0n1 /EFI /system.gz; then
    echo 'Take the USB stick out as soon as the computer has turned off, and turn it on again.'
else
    echo 'The computer turns off. To try again, turn it on again.'
fi
busybox sleep 15
busybox poweroff -f
SCRIPT
chmod 0755 "$DISK/init"
# The kernel reads this file at the start.
printf 'Hello from the Project Rust ext4 test image.\n' > "$DISK/hello.txt"

rm -rf "$STICK"
mkdir -p "$STICK"
cp -r "$ROOT/build/esp/EFI" "$STICK/"
IMAGE="$STICK/EFI/PROJECT/DISK.IMG"
truncate -s "$(($(du -sm "$DISK" | cut -f1) * 11 / 10 + 32))M" "$IMAGE"
mkfs.ext4 -q -F -b 4096 -L INSTALLER -E root_owner=0:0 -d "$DISK" "$IMAGE"
# The files belong to whoever runs this, but the kernel's first program expects root's.
for field in uid gid; do
    debugfs -w -R "set_inode_field /hello.txt $field 0" "$IMAGE" 2> "$WORK/log" || { cat "$WORK/log" >&2; exit 1; }
done
printf 'Created %s\n' "$STICK"
