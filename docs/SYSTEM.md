# The system of the PC

The desktop and its programs need more than a kernel: libraries, fonts, a service that knows the devices, and one that
mixes sounds. These are Debian 12's programs. `sudo make system` makes a file system with them and Firefox
(`tools/make_system.sh`), from a fixed day of Debian's archive. Only the settings in `system/` are Project Rust's:

| File | What it does |
|---|---|
| `inittab` | tells Debian's `init` what to start, and how to turn off and restart |
| `devices` | removes what the last start left in `/run`, `/tmp` and `/dev/shm`, and starts Debian's service for devices |
| `desktop` | runs the desktop ([DESKTOP.md](DESKTOP.md)), and turns the computer off or restarts it when that ends |
| `session` | runs beside the desktop: the bus for messages between programs, and PipeWire for sound |
| `program` | starts Discord or Steam, and fetches it from its makers at the first start |
| `discord.desktop`, `steam.desktop` | tell the desktop how to start these two |
| `not-fetched.html` | what Firefox shows if that did not work |
| `limits` | lets PipeWire's thread for sound go before others |

There is one user, `me`, without a password. The desktop comes up by itself, and nothing asks who is there. Programs run as
this user, never as root. The groups `video`, `render`, `input` and `audio` let the user use the devices.
`/etc/resolv.conf` leads to `/proc/net/pnp`, where the kernel names the name servers.

The desktop itself is not in the file system, so that this does not have to be made again whenever the desktop changes. It
becomes `/usr/bin/project-rust-desktop` in a copy.

## Discord and Steam

Neither may be handed out with this system, so both are on the taskbar from the start, but come from their makers with the first
click. `program` fetches a small part over HTTPS: the first program of Discord (5 MB, with a fixed checksum), or the two
packages of Steam that hold its own program (10 MB, with the checksums from Steam's list). It gets its final name only when it is
complete, so that a start after an interrupted one begins again. A second click meanwhile does nothing. The part then
opens a window that shows how far it is, fetches the newest version, and starts it. Discord takes about 0.5 GB in
`~/.config/discord` and Steam 2.3 GB in `~/.local/share/Steam`. Both keep themselves up to date.

If the small part cannot be fetched, Firefox says so and what to do. The two have the picture of their makers on the
taskbar from the next start of the desktop on, and before that their first letter.

`program` is a shell script that ends when Discord or Steam ends, and does nothing while they run. So it adds no latency to
input, pictures or sound, only a few milliseconds to each start.

## Latency and tests

The settings run only at the start and at the end, except for the services for devices and sound. So they add no latency
to input or pictures. Sound goes through PipeWire's mixer ([SOUND.md](SOUND.md)).

`make system-test` installs this system from a USB stick in QEMU, on a disk as large as that of the PC, and then starts it
twice from only this disk. It has no serial console, so the test can only look at the screen, move the mouse and
press keys. The desktop has to come up, a click has to start Firefox, and a typed address has to show a page. Clicks on
Discord and Steam then have to end with their sign-in windows: at the first start after fetching them, at the second from the
disk. Discord is left out if its servers do not answer the test's computer, and Steam without a real processor, because it is
too slow then. The test's computer has 10 GiB of memory: with 6, Steam crashes while it unpacks itself next to Firefox and
Discord. "Turn off" has to end QEMU and leave a disk without errors. The Debian test ([DEBIAN_TEST.md](DEBIAN_TEST.md)) adds more programs to the
same system and tests them.

## Installing it

`make install-stick` makes the files for a stick with an empty FAT32 file system that installs this system with the
desktop. It erases the whole disk, but only after someone has typed `ERASE`
([STARTUP.md](STARTUP.md#an-installed-disk)). Then the computer turns off, and starts from its disk once the stick is out.

## Trying it from a USB stick

`make desktop-stick` makes files for a stick with an empty FAT32 file system. The PC starts the desktop from it, with
the whole system in memory ([STARTUP.md](STARTUP.md#a-disk-in-memory)), and its own disk stays as it is. The system
takes almost 3 GiB of the memory. One of them is free for what programs write, and is lost when the computer turns off.
So Discord fits, but not Steam. Firefox does not run from a stick with only 6 GiB of memory; the PC has 16.
Secure Boot has to be off. `make system-test` starts such a stick too, next to a disk of another system, which has to be the
same afterwards. Each run on `main` in GitHub Actions hands out these files for 14 days, as `desktop-stick`.

## What is missing

- The time zone, which is UTC, and setting the clock from the network.
- Newer versions of Firefox and the other programs.
