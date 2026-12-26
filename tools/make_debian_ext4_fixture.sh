#!/usr/bin/env bash
# Construct a stock Debian bookworm userspace from a fixed archive snapshot.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CACHE="$ROOT/.debian-fixture"
IMAGE="$CACHE/nvme-ext4-debian.img"
SNAPSHOT=https://snapshot.debian.org/archive/debian/20250115T000000Z/
# Discord's small program for Linux, which fetches the newest version of the large one.
DISCORD=https://stable.dl2.discordapp.net/distro/app/stable/linux/x64/1.0.177/Discord.tar.gz
DISCORD_SHA256=25b8b59c2dfd1acd04282ae5bcebfe6ef3adb626126f06e5ac7f90ffbb5c6d74
# The newest version of Steam's client, which has no address of its own for older ones.
STEAM=https://client-update.steamstatic.com
if [[ "$EUID" != 0 ]]; then
    echo 'Run sudo make debian-fixture (root is required to preserve Debian file ownership).' >&2
    exit 1
fi
for tool in mmdebstrap mkfs.ext4 debugfs chroot truncate curl setpriv unzip; do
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
FETCHED="$(mktemp -d)"
trap 'rm -rf "$WORK" "$FETCHED"' EXIT
CONTENT="$WORK/root"
# Only the newer Mesa has a Vulkan driver for the emulator's graphics card.
FROM="[check-valid-until=no signed-by=/usr/share/keyrings/debian-archive-keyring.gpg] $SNAPSHOT"
export SOURCE_DATE_EPOCH=1736899200
mmdebstrap --mode=root --architectures=amd64,i386 --variant=minbase \
    --include=sysvinit-core,login,passwd,util-linux,libpam-modules,udev,weston,xwayland,fonts-inter,wine,wine64,wine32:i386,libgl1,mesa-vulkan-drivers,vulkan-tools,firefox-esr,chromium,bubblewrap,alsa-utils,dbus-daemon,pipewire,pipewire-pulse,wireplumber,libpulse0,libatomic1,libnotify4,libsecret-1-0,curl,ca-certificates,openssl,sqlite3:i386 \
    --aptopt='Acquire::Check-Valid-Until "false"' \
    --setup-hook='printf "Package: src:mesa src:libdrm\nPin: release n=bookworm-backports\nPin-Priority: 500\n" > "$1/etc/apt/preferences.d/mesa"' \
    bookworm "$CONTENT" "deb $FROM bookworm main" "deb $FROM bookworm-backports main"
# Configure stock init/getty/login; do not replace or patch Debian executables.
printf 'rust\n' > "$CONTENT/etc/hostname"
# The kernel tells the name servers there.
ln -sf /proc/net/pnp "$CONTENT/etc/resolv.conf"
cat > "$CONTENT/etc/inittab" <<'INITTAB'
id:2:initdefault:
nw:2:wait:/bin/sh /etc/device-news
wl:2:once:/bin/sh /etc/window
l0:0:wait:/sbin/halt -d -f -p
l6:6:wait:/sbin/reboot -d -f
s0:2345:respawn:/sbin/agetty -L 115200 ttyS0 vt100
INITTAB
# Debian's own programs announce the devices and listen, as root. The login test
# looks at the result.
cat > "$CONTENT/etc/device-news" <<'NEWS'
PATH=/usr/sbin:/usr/bin:/sbin:/bin
news=/run/device-news
udevadm monitor --kernel --property --subsystem-match=drm > $news 2>&1 &
# Wait until it listens, and then until it has written the news.
for text in KERNEL SEQNUM; do
    for second in 1 2 3 4 5 6 7 8 9 10; do
        grep -q $text $news && break
        sleep 1
    done
    test $text = SEQNUM || udevadm trigger --action=change --subsystem-match=input --subsystem-match=drm >> $news 2>&1
done
kill $!
# Debian's service for devices stays, and looks at each device once.
/lib/systemd/systemd-udevd --debug > /run/device-log 2>&1 &
for second in 1 2 3 4 5 6 7 8 9 10; do
    udevadm control --ping >> $news 2>&1 && break
    sleep 1
done
udevadm trigger --action=add --subsystem-match=input --subsystem-match=drm --subsystem-match=sound >> $news 2>&1
udevadm settle --timeout=60 >> $news 2>&1
NEWS
# Window systems ask for these to tell a keyboard from a mouse. The login test
# runs this.
cat > "$CONTENT/etc/device-check" <<'CHECK'
for input in event0:KEYBOARD event1:MOUSE; do
    udevadm info -q property -n /dev/input/${input%:*} | grep -qx ID_INPUT_${input#*:}=1 && continue
    echo "$input is not known"
    udevadm info -q property -n /dev/input/${input%:*}
    ls -l /run/udev /run/udev/data
    tail -n 60 /run/device-log
    exit 1
done
for second in 1 2 3 4 5 6 7 8 9 10; do
    grep -qx 'taken away: 19' /run/window-log && exit
    sleep 1
done
echo "the keyboard was not taken away"
cat /run/window-log
exit 1
CHECK
# Debian's service for devices knows the sound card, and its programs play a file and
# record one. The test compares the first with what QEMU's sound card has heard. The
# frames of the test's microphone have numbers (tools/usb_microphone.py), and only
# whole packets of them may be lost.
cat > "$CONTENT/etc/sound-check" <<'SOUND'
udevadm info -q property -p /sys/class/sound/card0 > /tmp/card
grep -qx SOUND_INITIALIZED=1 /tmp/card || { echo "the sound card is not known"; cat /tmp/card; exit 1; }
aplay -l | grep '^card 0: Headset ' || exit 1
perl -e 'my $frames = 48000;
    print "RIFF", pack("V", 36 + 4 * $frames), "WAVEfmt ", pack("VvvVVvv", 16, 1, 2, 48000, 192000, 4, 16), "data", pack("V", 4 * $frames);
    for my $number (0 .. $frames - 1) {
        my $sample = $number * 25717 & 0xFFFF;
        print pack("vv", $sample, $sample ^ 0xFFFF);
    }' > /tmp/sound.wav
aplay -D hw:0,0 /tmp/sound.wav || exit 1
arecord -D hw:0,0 -f S16_LE -r 48000 -c 2 -d 1 /tmp/recorded.wav || exit 1
perl -e 'local $/; open(my $file, "<:raw", "/tmp/recorded.wav"); my @samples = unpack("v*", substr(<$file>, 44));
    my ($expected, $count) = (undef, 0);
    while (my ($left, $right) = splice(@samples, 0, 2)) {
        my $number = $left * 19421 & 0xFFFF;
        $expected //= $number;
        $left == $right && $number < 65520 && ($number == $expected || $number % 48 + $expected % 48 == 0)
            or die "frame $count is $left, $right, number $number instead of $expected\n";
        $expected = ($number + 1) % 65520;
        $count++;
    }
    $count == 48000 or die "recorded $count frames\n";'
SOUND
# A copy that is faster than the disk and longer than the memory for files. The kernel
# makes the call again whenever the disk has to take some of it first.
cat > "$CONTENT/etc/copy-check" <<'COPY'
cd /tmp
truncate -s 700M long-file
cp --sparse=never long-file long-copy && cmp long-file long-copy && rm long-file long-copy && exit
echo "a long file was copied wrong"
ls -l long-file long-copy
exit 1
COPY
# What programs learn about themselves and others in /proc. The login test runs
# this as an ordinary user.
cat > "$CONTENT/etc/process-check" <<'PROCESSES'
fail() { echo "/proc is wrong about $1"; exit 1; }
test "$(readlink /proc/$$/exe)" = "$(readlink -f /bin/sh)" || fail "its program"
test "$(readlink /proc/self/cwd)" = "$(pwd -P)" || fail "the working directory"
sleep 60 3> /tmp/open-file &
# It has its arguments at once, and its libraries a moment later.
for second in 1 2 3 4 5 6 7 8 9 10; do
    test "$(tr '\0' ' ' < /proc/$!/cmdline)" = "sleep 60 " && grep -q ' r-xp .*/libc.so.6$' /proc/$!/maps && break
    sleep 1
done
test "$(tr '\0' ' ' < /proc/$!/cmdline)" = "sleep 60 " || fail "arguments"
test "$(readlink /proc/$!/fd/3)" = /tmp/open-file || fail "open files"
test "$(cat /proc/$!/comm)" = sleep || fail "the name"
grep -qx "PPid:[[:space:]]*$$" /proc/$!/status || fail "the parent"
grep -q "^$! (sleep) [RS] $$ " /proc/$!/stat || fail "the state"
grep -q ' r-xp .*/libc.so.6$' /proc/$!/maps || fail "memory"
grep -q '\[stack\]$' /proc/self/maps || fail "the stack"
test -d /proc/$!/task/$! || fail "threads"
kill $! && wait $!
test ! -e /proc/$! || fail "a process that has ended"
cat /proc/1/maps 2> /dev/null && fail "what an ordinary user may see"
grep -q '^MemTotal: *[1-9]' /proc/meminfo || fail "all memory"
grep -q '^flags.* sse2 ' /proc/cpuinfo || fail "the processor"
grep -q '^[^ ]* / ext4 ' /proc/mounts || fail "the disk"
# Another process can end after `ls` has read its name.
LC_ALL=C ls -l /proc/ > /tmp/listing 2> /tmp/ended
grep -v "^ls: cannot access '/proc/[0-9]*': No such file or directory$" /tmp/ended && { cat /tmp/listing; fail "its own files"; }
grep -q ' cpuinfo$' /tmp/listing || { cat /tmp/listing; fail "its own files"; }
PROCESSES
# Steam and its games need 32-bit programs. This one is Debian's for such processors. The
# login test runs the check.
cat > "$CONTENT/etc/narrow-check" <<'NARROW'
file=/tmp/narrow.db
test "$(od -An -tu1 -j4 -N1 "$(command -v sqlite3)" | tr -d ' ')" = 1 || { echo "sqlite3 has 64 bits"; exit 1; }
answer() { test "$1" = "$2" || { echo "a 32-bit program answered: $1"; exit 1; }; }
answer "$(sqlite3 $file 'create table t(n); with recursive c(n) as (select 1 union all select n + 1 from c where n < 30000)
    insert into t select n from c; select sum(n), 1.5 / 4 from t;')" '450015000|0.375'
sqlite3 $file "select n from t; select writefile('/tmp/narrow.txt', strftime('%Y', 'now'));" | tail -n 1 > /dev/null
answer "$(cat /tmp/narrow.txt)" "$(date -u +%Y)"
# Two of them write to one file, one after the other.
for n in 1 2; do sqlite3 -cmd '.timeout 60000' $file "update t set n = n + $n;" & done
wait
answer "$(sqlite3 $file 'select sum(n), count(*) from t;')" '450105000|30000'
# Such a program starts others.
answer "$(sqlite3 $file '.shell echo $((40 + 2)) $0')" '42 sh'
rm $file /tmp/narrow.txt
NARROW
# The programs of Firefox that show pages limit their system calls, and have their
# own users, network and root. The login test runs this as the user of Firefox.
cat > "$CONTENT/etc/sandbox-check" <<'SANDBOX'
hidden=1
for status in $(grep -ls '^Seccomp:.2$' /proc/[0-9]*/status); do
    process=${status%/status}
    missing=
    grep -q "^Uid:.$(id -u)[^0-9]" $status || missing="$missing user"
    for space in user net; do
        found=$(readlink $process/ns/$space) && test "$found" != "$(readlink /proc/self/ns/$space)" || missing="$missing $space"
    done
    root=$(readlink $process/root) && test "$root" != / || missing="$missing root"
    echo "$(cat $process/comm): root $root, not its own:${missing:- nothing}"
    test -n "$missing" || hidden=0
done
# The browser in Discord also hides the other processes.
test "$(unshare --user --pid --fork sh -c 'echo $$ $PPID')" = '1 0' || { echo "processes are not hidden"; hidden=1; }
# Steam starts games with bwrap, in a container with other files.
seen=$(bwrap --unshare-user --unshare-pid --ro-bind / / --dev-bind /dev /dev --proc /proc --tmpfs /tmp \
    --bind ~ /mnt --remount-ro /mnt --symlink usr/bin /tmp/link sh -c '
    touch ~/no 2>/dev/null || touch /mnt/no 2>/dev/null || echo kept
    test -d /mnt/.. && test -r /proc/self/status && echo > /dev/null && ls /tmp; readlink /tmp/link')
test "$seen" = 'kept
link
usr/bin' && test ! -e /tmp/link || { echo "wrong container: $seen"; hidden=1; }
exit $hidden
SANDBOX
# Chromium loads a page without a window, and prints what its script made of it. Its
# programs share memory through files here, where other systems mount a memory disk.
install -d -m 1777 "$CONTENT/dev/shm"
cat > "$CONTENT/etc/chromium.html" <<'PAGE'
<!DOCTYPE html><title>Test page</title><p id="sum">nothing</p>
<script>let sum = 0; for (let i = 0; i < 100000; i++) sum += i; document.getElementById("sum").textContent = "the script counted to " + sum;</script>
PAGE
cat > "$CONTENT/etc/chromium-check" <<'CHROMIUM'
cd
timeout 80 chromium --headless --dump-dom file:///etc/chromium.html > /tmp/page-text 2> /tmp/chromium-log
code=$?
grep -q '<p id="sum">the script counted to 4999950000</p>' /tmp/page-text && exit
echo "Chromium ended with $code"
cat /tmp/page-text
tail -n 40 /tmp/chromium-log
exit 1
CHROMIUM
# The desktop shows the window of a program that keeps drawing. There
# is no login manager and there are no virtual terminals, so it takes the devices
# itself. Debian's service for devices lets these two groups use them. Its status tells what
# someone chose in the launcher. Debian's own programs then end everything.
cat > "$CONTENT/etc/window" <<'WINDOW'
install -d -m 700 -o stage7 -g stage7 /run/window
# The server for X programs has its socket there.
install -d -m 1777 /tmp/.X11-unix
# WirePlumber asks systemd's library for the sessions, which looks for these.
mkdir -p /run/systemd/seats /run/systemd/sessions /run/systemd/users /run/systemd/machines
exec > /run/window-log 2>&1
runuser -u stage7 -- /bin/sh /etc/window-user &
# The test puts Project Rust's desktop here.
runuser -u stage7 -- env HOME=/home/stage7 XDG_RUNTIME_DIR=/run/window WAYLAND_DISPLAY=wayland-1 project-rust-desktop
status=$?
echo "the desktop ended with $status"
case $status in
    10) /sbin/poweroff ;;
    11) /sbin/reboot ;;
esac
WINDOW
# Debian's login programs let this user's programs ask for these priorities, as the
# package of PipeWire recommends for sound. The login test runs the check.
cat > "$CONTENT/etc/security/limits.d/90-sound.conf" <<'LIMITS'
stage7 - rtprio 95
stage7 - nice -11
LIMITS
cat > "$CONTENT/etc/priority-check" <<'PRIORITY'
for stat in /proc/[0-9]*/task/[0-9]*/stat; do
    process=${stat%/task/*}
    test "$(cat $process/comm 2> /dev/null)" = pipewire || continue
    # From the state on, the 38th field is the priority and the 39th the policy.
    set -- $(sed 's/.*) //' $stat)
    echo "a thread of pipewire has the policy ${39} and the priority ${38}"
    test "${39}" = 1 && test "${38}" -gt 0 && exit
done
exit 1
PRIORITY
# PipeWire takes the sound card and mixes what programs play. WirePlumber finds the
# card for it, and pipewire-pulse listens where Firefox looks for a sound server.
cat > "$CONTENT/etc/sound-service" <<'SERVICE'
until_there() {
    for second in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do
        "$@" && return
        sleep 1
    done
    echo "gave up: $*"
}
export DBUS_SESSION_BUS_ADDRESS=unix:path=$XDG_RUNTIME_DIR/bus
dbus-daemon --session --address=$DBUS_SESSION_BUS_ADDRESS --fork --nopidfile
pipewire &
until_there test -S $XDG_RUNTIME_DIR/pipewire-0
wireplumber &
pipewire-pulse &
until_there test -S $XDG_RUNTIME_DIR/pulse/native
# The test compares the frames, so they have to stay as loud as they are.
until_there wpctl set-volume @DEFAULT_AUDIO_SINK@ 1.0
wpctl status
SERVICE
cat > "$CONTENT/etc/window-user" <<'WINDOW'
id
ls -l /dev/dri /dev/input
# EVIOCREVOKE takes the keyboard away from this program: reading then fails with
# ENODEV. The login test looks for the result.
perl -e 'open(my $keyboard, "<", "/dev/input/event0") or die $!;
    ioctl($keyboard, 0x40044591, 0) or die $!;
    print defined(sysread($keyboard, my $event, 24)) ? "still there" : "taken away: " . ($! + 0), "\n"'
export PATH=/usr/bin:/bin HOME=/home/stage7
cd
export XDG_RUNTIME_DIR=/run/window WAYLAND_DISPLAY=wayland-1
for second in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do
    test -S $XDG_RUNTIME_DIR/$WAYLAND_DISPLAY && break
    sleep 1
done
weston-simple-shm &
# Later the login test names a page here, for a browser.
until test -s /tmp/page; do sleep 1; done
kill $!
sh /etc/sound-service > $XDG_RUNTIME_DIR/sound-log 2>&1
MOZ_ENABLE_WAYLAND=1 firefox-esr "$(cat /tmp/page)"
echo "the browser ended with $?"
WINDOW
# A second desktop without a screen draws with the graphics card, through Mesa. A program
# does too, and hands its frames over as buffers of the card (dma-buf). It is told after
# each frame when to draw the next.
cat > "$CONTENT/etc/graphics-check" <<'GRAPHICS'
export XDG_RUNTIME_DIR=/tmp/graphics
mkdir -m 700 $XDG_RUNTIME_DIR
cd $XDG_RUNTIME_DIR
weston --backend=headless-backend.so --use-gl --shell=desktop-shell.so --socket=card > desktop-log 2>&1 &
for second in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do
    test -S card && break
    sleep 1
done
WAYLAND_DISPLAY=card WAYLAND_DEBUG=1 timeout 8 weston-simple-egl > program-log 2>&1
kill $!
frames=$(grep -c 'wl_callback.*done' program-log)
echo "$frames frames"
grep -m 1 'create_immed(\|create_prime_buffer(' program-log && grep 'GL renderer: virgl' desktop-log \
    && grep 'explicit sync: yes' desktop-log && test $frames -ge 30 && exit
ls -l /dev/dri
id
grep -v '^ .*GL_' desktop-log
head -n 60 program-log
exit 1
GRAPHICS
# The same with Vulkan, which draws a turning cube. The second cube is for the desktop on
# the screen. That one does not take buffers of the card, so the program copies its pictures.
cat > "$CONTENT/etc/vulkan-check" <<'VULKAN'
export XDG_RUNTIME_DIR=/tmp/vulkan VK_DRIVER_FILES=/usr/share/vulkan/icd.d/virtio_icd.x86_64.json
mkdir -m 700 $XDG_RUNTIME_DIR
cd $XDG_RUNTIME_DIR
weston --backend=headless-backend.so --use-gl --shell=desktop-shell.so --socket=card > desktop-log 2>&1 &
for second in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do
    test -S card && break
    sleep 1
done
WAYLAND_DISPLAY=card WAYLAND_DEBUG=1 timeout 30 vkcube-wayland --c 100 > program-log 2>&1
result=$?
kill $!
frames=$(grep -c 'wl_surface.*commit' program-log)
echo "result $result after $frames frames"
if grep 'Selected GPU 0: Virtio-GPU Venus' program-log && grep -m 1 'create_immed(' program-log \
    && test $result = 0 && test $frames -ge 100; then
    XDG_RUNTIME_DIR=/run/window WAYLAND_DISPLAY=wayland-1 MESA_VK_WSI_DEBUG=sw vkcube-wayland > screen-log 2>&1 &
    exit
fi
vulkaninfo --summary
grep -v 'wl_registry\|wl_drm\|wl_buffer\|wl_callback' program-log | tail -n 60
tail -n 20 desktop-log
exit 1
VULKAN
# Discord starts in place of Firefox and gets to its login screen. Its own list of pages
# tells when, and the test then looks at the screen.
cat > "$CONTENT/etc/discord-check" <<'DISCORD'
cd
for name in /proc/[0-9]*/comm; do
    process=${name#/proc/}
    grep -qsx 'firefox.*' $name && kill ${process%/comm} 2> /dev/null
done
export XDG_RUNTIME_DIR=/run/window WAYLAND_DISPLAY=wayland-1 DBUS_SESSION_BUS_ADDRESS=unix:path=/run/window/bus
.config/discord/app-*/Discord --ozone-platform=wayland --enable-logging=stderr --remote-debugging-port=9333 > /tmp/discord-log 2>&1 &
end=$(($(date +%s) + $1))
while test $(date +%s) -lt $end; do
    curl -s -m 5 http://127.0.0.1:9333/json/list > /tmp/discord-pages
    grep -q '"url": "https://discord.com/login' /tmp/discord-pages && exit
    sleep 1
done
echo "Discord does not get to its login screen"
cat /tmp/discord-pages
tail -n 60 /tmp/discord-log
exit 1
DISCORD
# Steam starts in place of Discord, as an X program. The browser that shows its window runs in
# a container of Steam's own. Its list of pages tells when Steam asks who wants to sign in.
cat > "$CONTENT/etc/steam-check" <<'STEAM'
cd
for name in /proc/[0-9]*/comm; do
    process=${name#/proc/}
    grep -qsx 'Discord.*\|firefox.*' $name && kill ${process%/comm} 2> /dev/null
done
export XDG_RUNTIME_DIR=/run/window DISPLAY=:0 DBUS_SESSION_BUS_ADDRESS=unix:path=/run/window/bus
Steam/steam.sh -noverifyfiles -cef-enable-debugging > /tmp/steam-log 2>&1 &
end=$(($(date +%s) + $1))
while test $(date +%s) -lt $end; do
    curl -s -m 5 http://127.0.0.1:8080/json/list > /tmp/steam-pages
    grep -q '"title": "Sign in to Steam"' /tmp/steam-pages && exit
    sleep 1
done
echo "Steam does not ask who wants to sign in"
cat /tmp/steam-pages
tail -n 60 /tmp/steam-log
tail -n 30 Steam/logs/webhelper*.txt
exit 1
STEAM
# Wine runs Windows programs, and Proton is made from it. It sets up its folders, lets the
# command line of Windows write files, and then shows a game. The second command line and the
# game are programs for 32-bit Windows.
cat > "$CONTENT/etc/wine-check" <<'WINE'
cd
for name in /proc/[0-9]*/comm; do
    process=${name#/proc/}
    grep -qsx 'steam.*' $name && kill ${process%/comm} 2> /dev/null
done
export XDG_RUNTIME_DIR=/run/window DISPLAY=:0 WINEDEBUG=err+all,fixme-all WINEDLLOVERRIDES=mscoree,mshtml=
wine wineboot --init > /tmp/wine-log 2>&1
/usr/lib/wine/wine64 cmd /c 'ver & echo written by %PROCESSOR_ARCHITECTURE%> C:\note.txt' > /tmp/wine-version 2>> /tmp/wine-log
wine cmd /c 'echo then by %PROCESSOR_ARCHITECTURE%>> C:\note.txt' 2>> /tmp/wine-log
if grep -q 'Microsoft Windows' /tmp/wine-version && test "$(tr -d '\r' < .wine/drive_c/note.txt)" = 'written by AMD64
then by x86'; then
    wine winemine >> /tmp/wine-log 2>&1 &
    exit
fi
echo "Windows programs do not run"
cat /tmp/wine-version .wine/drive_c/note.txt
tail -n 40 /tmp/wine-log
exit 1
WINE
chroot "$CONTENT" /usr/sbin/useradd -m -s /bin/sh -G video,render,input,audio stage7
# Disposable local QEMU-only account; no network or host credentials.
printf 'stage7:rust-test\n' | chroot "$CONTENT" /usr/sbin/chpasswd
# Discord installs itself in the home of its user.
curl -fsSL --retry 3 "$DISCORD" -o "$FETCHED/discord.tar.gz"
sha256sum --check --quiet <<< "$DISCORD_SHA256  $FETCHED/discord.tar.gz"
mkdir -p "$FETCHED/program" "$FETCHED/home/.config/discord"
tar -xzf "$FETCHED/discord.tar.gz" -C "$FETCHED/program" --no-same-owner
updater="$(find "$FETCHED/program" -name updater_bootstrap -type f)"
chown -R nobody: "$FETCHED"
(cd "$FETCHED/home" && setpriv --reuid=nobody --regid=nogroup --clear-groups env HOME="$FETCHED/home" \
    "$updater" "$FETCHED/home/.config/discord" stable --distribution app --no-gui)
test -x "$(echo "$FETCHED"/home/.config/discord/app-*/Discord)"
cp -a "$FETCHED/home/.config" "$CONTENT/home/stage7/"
chown -R --reference="$CONTENT/home/stage7" "$CONTENT/home/stage7/.config"
# Steam's client consists of a list with checksums and many packages. Two of them have a
# small program that gets the others and unpacks them.
curl -fsSL --retry 3 "$STEAM/steam_client_steamrt64" -o "$FETCHED/steam-list"
mkdir -p "$FETCHED/packages" "$FETCHED/home/Steam"
awk -F'"' '$2 == "file" { file = $4 } $2 == "sha2" { print $4 "  " file }' "$FETCHED/steam-list" \
    | grep -E '  steam_(steamrt_)?steamrt64\.zip\.[0-9a-f]+$' > "$FETCHED/steam-sums"
test "$(wc -l < "$FETCHED/steam-sums")" = 2
while read -r _ package; do
    curl -fsSL --retry 3 "$STEAM/$package" -o "$FETCHED/packages/$package"
done < "$FETCHED/steam-sums"
(cd "$FETCHED/packages" && sha256sum --check --quiet "$FETCHED/steam-sums")
for package in "$FETCHED"/packages/*; do unzip -q -o "$package" -d "$FETCHED/home/Steam"; done
chmod 755 "$FETCHED/home/Steam/steam.sh" "$FETCHED/home/Steam/steamrt64/steam"
chown -R nobody: "$FETCHED/home"
# Without a screen it ends with an error, but only after it has unpacked everything.
(cd "$FETCHED/home" && setpriv --reuid=nobody --regid=nogroup --clear-groups env -i PATH=/usr/bin:/bin \
    HOME="$FETCHED/home" timeout 600 Steam/steamrt64/steam > "$FETCHED/steam-log" 2>&1) || true
if ! grep -q 'Verification complete' "$FETCHED/home/Steam/logs/bootstrap_log.txt" \
    || [[ ! -e "$FETCHED/home/Steam/package/steam_client_steamrt64.installed" ]]; then
    echo 'Steam did not install itself.' >&2
    tail -n 40 "$FETCHED/steam-log" "$FETCHED/home/Steam/logs/bootstrap_log.txt" >&2
    exit 1
fi
rm -rf "$FETCHED"/home/Steam/{package/*.zip*,logs,ubuntu12_32/steam-runtime.old}
# The test does not wait for a newer version.
echo 'BootStrapperInhibitAll=enable' > "$FETCHED/home/Steam/steam.cfg"
mv "$FETCHED/home/Steam" "$CONTENT/home/stage7/"
chown -R --reference="$CONTENT/home/stage7" "$CONTENT/home/stage7/Steam"
ln -s sbin/init "$CONTENT/init"
printf 'Hello from the Project Rust ext4 test image.\n' > "$CONTENT/hello.txt"
chmod 0644 "$CONTENT/hello.txt"
# Fixed package archive, geometry, UUID and hash seed; not a byte-identical image.
truncate -s 8G "$WORK/debian.img"
E2FSPROGS_FAKE_TIME="$SOURCE_DATE_EPOCH" mkfs.ext4 -q -F -b 4096 \
    -L PA-STAGE7 -U 5041534d-0000-4000-8000-000000000007 \
    -E hash_seed=5041534d-0000-4000-8000-000000000008,root_owner=0:0 \
    -d "$CONTENT" "$WORK/debian.img"
# ext4 root i_links_count is two plus its immediate child directories.
# mkfs.ext4 creates lost+found itself; all other root directories come from
# the mmdebstrap tree. Cross-check the on-disk inode against that entry set.
root_child_dirs="$(find "$CONTENT" -mindepth 1 -maxdepth 1 -type d -printf '.' | wc -c)"
expected_root_links=$((root_child_dirs + 3))
root_stat="$(debugfs -R 'stat <2>' "$WORK/debian.img" 2>/dev/null)"
root_links="$(sed -nE 's/.*Links:[[:space:]]*([0-9]+).*/\1/p' <<< "$root_stat")"
if [[ ! "$root_links" =~ ^[0-9]+$ || "$root_links" -ne "$expected_root_links" ]]; then
    printf 'Debian root link count mismatch: debugfs=%s expected=%s (child directories=%s plus lost+found and dot entries)\n' \
        "${root_links:-missing}" "$expected_root_links" "$root_child_dirs" >&2
    exit 1
fi
chmod 0644 "$WORK/debian.img"
if [[ -n "${SUDO_UID:-}" && -n "${SUDO_GID:-}" ]]; then
    chown "$SUDO_UID:$SUDO_GID" "$WORK/debian.img"
fi
mv -f "$WORK/debian.img" "$IMAGE"
printf 'Created %s from %s\n' "$IMAGE" "$SNAPSHOT"
