# The Debian test

Build on an amd64 Debian/Ubuntu host with mmdebstrap, unzip, e2fsprogs, standard coreutils, the
repository toolchain, curl, Docker, QEMU and OVMF. Access to the Debian snapshot archive and to
the download servers of Discord and Steam is required, and so are the packages of `BOOTSTRAP_INCLUDE_GRAPHICS=1` ([GRAPHICS.md](GRAPHICS.md)).
Run from the repository root:

```sh
sudo make debian-fixture
make debian-test
```

The fixture is cached at `.debian-fixture/nvme-ext4-debian.img` outside `build/`, which
native builds replace transactionally. `make clean` removes build outputs, not this
fixture; remove the cache separately when desired.

The 8 GiB ext4 fixture uses Debian bookworm amd64 minbase at archive snapshot
20250115T000000Z, with stock sysvinit, getty, login, shell, udev, Xwayland, weston, Firefox ESR,
PipeWire, WirePlumber, alsa-utils and Wine binaries. Mesa is newer, from bookworm-backports of the same
snapshot. Only the fixture configuration is changed: /init points to /sbin/init, inittab
runs `/etc/device-news` and starts a serial getty, and a disposable non-root account is
provisioned. `device-news` lets `udevadm monitor` listen for news about the screen while
`udevadm trigger` announces all devices. Then it starts Debian's udev service and lets
it look at the screen, the sound card, the keyboard and the mouse. `/etc/window` starts Project
Rust's desktop ([DESKTOP.md](DESKTOP.md)) and a program that draws in a window all the
time. They and Firefox run as the disposable account, which the groups `video`,
`input` and `audio` let use the screen, the input devices and the sound card. When the test names a page in `/tmp/page`, `/etc/sound-service`
starts PipeWire, which owns the sound card from then on, and Firefox takes that program's
place. `/etc/resolv.conf` leads to `/proc/net/pnp`, where the kernel names the name
servers. The image pins the package source and filesystem geometry/IDs, but password
salt and host-tool-generated metadata are not byte-reproducible. Do not deploy this
fixture as a real system. The image also has Discord's own program for Linux: a small one
with a fixed checksum, which has fetched the newest version of the large one. The newest version of Steam's client
is there too. It installed itself while the image was made, and does not look for updates. QEMU's network card (RTL8139C+) is connected to QEMU's own
small network; nothing can reach the guest from outside.

The harness copies the disk and firmware variable store before booting, and installs the desktop in
the copy, so the image does not depend on it; it never modifies the source image. It responds to login and password prompts, and waits for a
shell prompt. There `udevadm` has to find the screen through `/sys`, with the same
library that window programs use. The news from the start must be about the screen and
not about input devices. Debian's udev service must have marked the keyboard and the
mouse as such; if not, the end of its log is shown. A program must have lost the
keyboard after `EVIOCREVOKE`. `/etc/process-check` compares what `/proc` says about
running programs with the truth. `/etc/copy-check` copies a file of 700 MB, more than the memory for
files has room for, and compares both. Then follows a printf command whose literal text does
not contain the expected output marker. Only a complete PA_DEBIAN_LOGIN_OK output line
following those transitions passes. After that the harness looks at QEMU's screen twice:
the middle must have many colors and must have changed. If not, the test ends with
NO_WINDOW and shows what the desktop said. Then QEMU moves the mouse to the first button of the
taskbar and clicks, which must open the launcher, and the Escape key must close it, or the test ends
with NO_LAUNCHER. Then QEMU plugs in a second mouse and
pulls it out again. The udev service and the desktop must notice both; if not, the
test ends with NOT_PLUGGED_IN or NOT_PULLED_OUT. `/etc/sound-check` asks the udev service
about the sound card, plays a file with `aplay` and records the harness's USB microphone
with `arecord` for a second, whose frames have numbers; if that fails, the test ends with
NO_SOUND. After everything else, each frame of the file must be in the recording of
QEMU's sound card, or the test ends with WRONG_SOUND. The frames of the page must follow
in order; up to 100 ms of them may be missing, because a busy computer can be too late, and
the test says how many. Otherwise it ends with WRONG_PAGE_SOUND. Then `/etc/resolv.conf` must name
QEMU's name server, and a program sends a UDP datagram to the harness and prints the
answer; if that fails, the test ends with NO_NETWORK. Then `curl` gets the certificate
of a server in the harness, downloads 8 MB from it with HTTPS and sends them back; both
sides compare the contents, and a difference ends the test with NO_DOWNLOAD. Then
`/etc/chromium-check` lets Chromium load a page without a window and print what its
script made of it. Chromium refuses to start without its sandbox. If the text is wrong,
the test ends with NO_CHROMIUM and shows what Chromium said. Then
Firefox opens a page of the harness. The page's script asks the harness for a color, a
new one in each test, and the middle of the screen must take exactly this color within
five minutes (`--page-timeout`); if not, the test ends with NO_PAGE. Then the harness presses a key, and the page plays a second of
sound, whose frames have numbers; if the page does not say that it has finished, the test
ends with NO_PAGE_SOUND and shows what PipeWire said. A thread of PipeWire must have a
real-time priority, or the test ends with NO_PRIORITY. By then some
minutes have passed, and the guest's clock must still agree with QEMU's clock chip,
where the kernel got the time, and may be at most 0.3 seconds behind it; if not, the
test ends with WRONG_CLOCK. `/etc/sandbox-check` looks for a program of Firefox that runs
as the ordinary user, has limited its system calls with `seccomp`, and has its own users,
network and root; if there is none, the test ends with NOT_RESTRICTED.
Then `curl` tries `https://example.com`. The harness prints whether that worked, and
if not what `curl` said, but the result of the test does not depend on it, because the
internet can fail.

Finally `/etc/discord-check` ends Firefox and starts Discord. Within three minutes, or
`--page-timeout` without a real processor, Discord must say that it shows
`https://discord.com/login`, or the test ends with NO_DISCORD and shows what Discord said.
Then the screen must have the many colors of that page's painted background, or the test
ends with NO_LOGIN_SCREEN. Discord needs its servers for this, so the harness first asks
`discord.com` itself. If there is no answer, it says so and leaves this part out. If a
change of Discord's page ever stops this part, compare with an ordinary Linux.

Then `/etc/steam-check` ends Discord and starts Steam, which is an X program and shows
its window through Xwayland. Within five minutes the browser that Steam runs in its own container
must have the page "Sign in to Steam", and the screen must show the blue button of that window.
If not, the test ends with NO_SIGN_IN, shows what Steam and its browser said, and keeps the
picture beside the serial log. Steam gives up on its browser if the computer is very
slow, so without a real processor (KVM) the harness says so and leaves this part out.
Nobody signs in.

On such a computer `/etc/wine-check` then ends Steam and lets Wine set up its folders. The command
line of Windows must name its version and write a file, the one for 32-bit Windows must add to it, and the screen must show the
green fields of Wine's Minesweeper, also a 32-bit program. If not, the test ends with NO_WINE. Then Wine runs `tools/fixtures/direct3d_probe.rs`, a Windows program
that the harness hands over. It draws a turning triangle with Direct3D 11, so the middle of the screen
must have many colors and change, or the test ends with NO_DIRECT3D. It runs twice: Wine passes
Direct3D on to OpenGL first, and then to Vulkan, as Proton does.

At the end QEMU clicks "Turn off" in the launcher. The desktop closes the open windows and ends,
`/etc/window` calls Debian's own `poweroff`, and QEMU must end by itself within two minutes, or the
test ends with NOT_TURNED_OFF.

Kernel READY alone, a timeout, a failed login, or a missing fixture
fails. Serial and QEMU stderr are retained in build/debian-test.*.log.

## Interpreting CI

If `/dev/kvm` can be used, the real processor runs the guest, which is much faster and
closer to the target PC. The test says which way it runs. All other tests emulate the
processor. While Firefox starts, the test looks 20 times a second at what the first
processor does. Afterwards it prints how often it saw programs and each function of the
kernel, which shows what makes them wait.

The hosted native workflow runs this test in a job of its own, next to the other
emulator tests, once the kernel is built. It builds the fixture once with `mmdebstrap`
and caches the image; the repository variable `PA_DEBIAN_IMAGE` can name a prebuilt
image on the runner instead. A change passes only if this test does. On any other result
it prints the end of the serial log. `INIT_EXITED` means `/sbin/init` or its dynamic
linker ended. Only the complete login, shell-prompt and `PA_DEBIAN_LOGIN_OK` output
sequence counts as success. A kernel READY marker alone is not Debian acceptance. The
host protocol tests continue to exercise fragmented prompts, missing login, failed
authentication and rejection of echoed or partial markers.
