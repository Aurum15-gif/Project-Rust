# Functions that make a Debian system with the settings in system/. Two scripts read this file:
# make_system.sh makes the system of the PC, and make_debian_ext4_fixture.sh adds what tests need.
CACHE="$ROOT/.debian-fixture"
SNAPSHOT=https://snapshot.debian.org/archive/debian/20250115T000000Z/
export SOURCE_DATE_EPOCH=1736899200
PACKAGES=sysvinit-core,login,passwd,util-linux,libpam-modules,udev,xwayland,fonts-inter
PACKAGES+=,libgl1,mesa-vulkan-drivers,firefox-esr,bubblewrap,ca-certificates,curl
PACKAGES+=,dbus-daemon,pipewire,pipewire-pulse,wireplumber,libpulse0
# Discord needs these.
PACKAGES+=,libatomic1,libnotify4,libsecret-1-0
# Steam comes in packages for unzip. It is an X program, and Xwayland ends without EGL.
PACKAGES+=,unzip,libegl1

# Look for these programs, and make the directories WORK and CONTENT for the files.
prepare() {
    if [[ "$EUID" != 0 ]]; then
        echo 'Run this with sudo (root is required to preserve Debian file ownership).' >&2
        exit 1
    fi
    local tool
    for tool in mmdebstrap mkfs.ext4 debugfs chroot truncate "$@"; do
        command -v "$tool" >/dev/null || { echo "Missing $tool" >&2; exit 1; }
    done
    if [[ -L "$CACHE" || ( -e "$CACHE" && ! -d "$CACHE" ) ]]; then
        echo "Refusing non-directory or symbolic-link fixture cache: $CACHE" >&2
        exit 1
    fi
    mkdir -p "$CACHE"
    if [[ -n "${SUDO_UID:-}" && -n "${SUDO_GID:-}" ]]; then
        chown "$SUDO_UID:$SUDO_GID" "$CACHE"
    fi
    WORK="$(mktemp -d "$CACHE/.work.XXXXXX")"
    CONTENT="$WORK/root"
}

# Fill CONTENT with the system. The arguments are more packages, for tests.
make_root() {
    # Only the newer Mesa has a Vulkan driver for the emulator's graphics card.
    local from="[check-valid-until=no signed-by=/usr/share/keyrings/debian-archive-keyring.gpg] $SNAPSHOT" packages="$PACKAGES"
    if (( $# )); then packages+=",$(IFS=,; echo "$*")"; fi
    mmdebstrap --mode=root --architectures=amd64,i386 --variant=minbase --include="$packages" \
        --aptopt='Acquire::Check-Valid-Until "false"' \
        --setup-hook='printf "Package: src:mesa src:libdrm\nPin: release n=bookworm-backports\nPin-Priority: 500\n" > "$1/etc/apt/preferences.d/mesa"' \
        bookworm "$CONTENT" "deb $from bookworm main" "deb $from bookworm-backports main"
    # Debian's own init and services run with these settings; none of its programs is replaced.
    printf 'rust\n' > "$CONTENT/etc/hostname"
    # The kernel tells the name servers there.
    ln -sf /proc/net/pnp "$CONTENT/etc/resolv.conf"
    install -m 0644 "$ROOT/system/inittab" "$CONTENT/etc/inittab"
    install -m 0644 "$ROOT/system/limits" "$CONTENT/etc/security/limits.d/90-sound.conf"
    install -d "$CONTENT/usr/lib/project-rust"
    install -m 0644 "$ROOT"/system/{devices,desktop,session,program,not-fetched.html} "$CONTENT/usr/lib/project-rust/"
    install -m 0644 "$ROOT"/system/*.desktop "$CONTENT/usr/share/applications/"
    # Programs share memory through files here, where other systems mount a memory disk.
    install -d -m 1777 "$CONTENT/dev/shm"
    chroot "$CONTENT" /usr/sbin/useradd -m -s /bin/sh -G video,render,input,audio me
    ln -s sbin/init "$CONTENT/init"
    # The kernel reads this file at the start.
    printf 'Hello from the Project Rust ext4 test image.\n' > "$CONTENT/hello.txt"
    chmod 0644 "$CONTENT/hello.txt"
}

# Make the file IMAGE with a file system of this SIZE and NAME that holds CONTENT.
make_image() {
    local image="$1" size="$2" name="$3" children expected status links
    # Fixed package archive, geometry, UUID and hash seed; not a byte-identical image.
    truncate -s "$size" "$WORK/image"
    E2FSPROGS_FAKE_TIME="$SOURCE_DATE_EPOCH" mkfs.ext4 -q -F -b 4096 \
        -L "$name" -U 5041534d-0000-4000-8000-000000000007 \
        -E hash_seed=5041534d-0000-4000-8000-000000000008,root_owner=0:0 \
        -d "$CONTENT" "$WORK/image"
    # ext4 root i_links_count is two plus its immediate child directories.
    # mkfs.ext4 creates lost+found itself; all other root directories come from
    # the mmdebstrap tree. Cross-check the on-disk inode against that entry set.
    children="$(find "$CONTENT" -mindepth 1 -maxdepth 1 -type d -printf '.' | wc -c)"
    expected=$((children + 3))
    status="$(debugfs -R 'stat <2>' "$WORK/image" 2>/dev/null)"
    links="$(sed -nE 's/.*Links:[[:space:]]*([0-9]+).*/\1/p' <<< "$status")"
    if [[ ! "$links" =~ ^[0-9]+$ || "$links" -ne "$expected" ]]; then
        printf 'Debian root link count mismatch: debugfs=%s expected=%s (child directories=%s plus lost+found and dot entries)\n' \
            "${links:-missing}" "$expected" "$children" >&2
        exit 1
    fi
    chmod 0644 "$WORK/image"
    if [[ -n "${SUDO_UID:-}" && -n "${SUDO_GID:-}" ]]; then
        chown "$SUDO_UID:$SUDO_GID" "$WORK/image"
    fi
    mv -f "$WORK/image" "$image"
    printf 'Created %s from %s\n' "$image" "$SNAPSHOT"
}
