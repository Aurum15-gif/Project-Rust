#!/usr/bin/env bash
# Make the disk of the Debian test: the system of the PC (debian_system.sh) with a way to log in,
# more programs, and checks.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT/tools/debian_system.sh"
# Discord's small program for Linux, which fetches the newest version of the large one.
DISCORD=https://stable.dl2.discordapp.net/distro/app/stable/linux/x64/1.0.177/Discord.tar.gz
DISCORD_SHA256=25b8b59c2dfd1acd04282ae5bcebfe6ef3adb626126f06e5ac7f90ffbb5c6d74
# The newest version of Steam's client, which has no address of its own for older ones.
STEAM=https://client-update.steamstatic.com
prepare curl setpriv unzip
FETCHED="$(mktemp -d)"
trap 'rm -rf "$WORK" "$FETCHED"' EXIT
make_root weston wine wine64 wine32:i386 vulkan-tools chromium alsa-utils openssl sqlite3:i386
# The test logs in over the serial port. Before the system starts its service for devices, it listens itself.
sed -i '/^dv:/i nw:2:wait:/bin/sh /etc/device-news' "$CONTENT/etc/inittab"
echo 's0:2345:respawn:/sbin/agetty -L 115200 ttyS0 vt100' >> "$CONTENT/etc/inittab"
# Debian's own programs announce the devices and listen, as root. The login test
# looks at the result, which must not be where the system cleans up.
cat > "$CONTENT/etc/device-news" <<'NEWS'
PATH=/usr/sbin:/usr/bin:/sbin:/bin
news=/var/device-news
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
# Chromium loads a page without a window, and prints what its script made of it.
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
# The login test runs this.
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
# The test needs the sound card for other programs first. So this runs beside the desktop, which
# shows the window of a program that keeps drawing, and later starts what the system has there.
mv "$CONTENT/usr/lib/project-rust/session" "$CONTENT/etc/system-session"
cat > "$CONTENT/usr/lib/project-rust/session" <<'WINDOW'
id
ls -l /dev/dri /dev/input
# EVIOCREVOKE takes the keyboard away from this program: reading then fails with
# ENODEV. The login test looks for the result.
perl -e 'open(my $keyboard, "<", "/dev/input/event0") or die $!;
    ioctl($keyboard, 0x40044591, 0) or die $!;
    print defined(sysread($keyboard, my $event, 24)) ? "still there" : "taken away: " . ($! + 0), "\n"'
for second in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do
    test -S $XDG_RUNTIME_DIR/$WAYLAND_DISPLAY && break
    sleep 1
done
weston-simple-shm &
# Later the login test names a page here, for a browser.
until test -s /tmp/page; do sleep 1; done
kill $!
sh /etc/system-session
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
# Disposable local QEMU-only account; no network or host credentials.
printf 'me:rust-test\n' | chroot "$CONTENT" /usr/sbin/chpasswd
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
cp -a "$FETCHED/home/.config" "$CONTENT/home/me/"
chown -R --reference="$CONTENT/home/me" "$CONTENT/home/me/.config"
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
mv "$FETCHED/home/Steam" "$CONTENT/home/me/"
chown -R --reference="$CONTENT/home/me" "$CONTENT/home/me/Steam"
make_image "$CACHE/nvme-ext4-debian.img" 8G PA-STAGE7
