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
| `limits` | lets PipeWire's thread for sound go before others |

There is one user, `me`, without a password. The desktop comes up by itself, and nothing asks who is there. Programs run as
this user, never as root. The groups `video`, `render`, `input` and `audio` let the user use the devices.
`/etc/resolv.conf` leads to `/proc/net/pnp`, where the kernel names the name servers.

The desktop itself is not in the file system, so that this does not have to be made again whenever the desktop changes. It
becomes `/usr/bin/project-rust-desktop` in a copy.

The settings run only at the start and at the end, except for the services for devices and sound. So they add no latency
to input or pictures. Sound goes through PipeWire's mixer ([SOUND.md](SOUND.md)).

`make system-test` installs this system from a USB stick in QEMU, on a disk as large as that of the PC, and then starts it
twice from only this disk. It has no serial console, so the test can only look at the screen, move the mouse and
press keys. The desktop has to come up, a click has to start Firefox, a typed address has to show a page, and "Turn off" has
to end QEMU and leave a disk without errors. The Debian test ([DEBIAN_TEST.md](DEBIAN_TEST.md)) adds more programs to the
same system and tests them.

## Installing it

`make install-stick` makes the files for a stick with an empty FAT32 file system that installs this system with the
desktop. It erases the whole disk, but only after someone has typed `ERASE`
([STARTUP.md](STARTUP.md#an-installed-disk)). Then the computer turns off, and starts from its disk once the stick is out.

## Trying it from a USB stick

`make desktop-stick` makes files for a stick with an empty FAT32 file system. The PC starts the desktop from it, with
the whole system in memory ([STARTUP.md](STARTUP.md#a-disk-in-memory)), and its own disk stays as it is. The system
takes almost 3 GiB of the memory. One of them is free for what programs write, and is lost when the computer turns off.
Firefox does not run from a stick with only 6 GiB of memory; the PC has 16.
Secure Boot has to be off. `make system-test` starts such a stick too, next to a disk of another system, which has to be the
same afterwards. Each run on `main` in GitHub Actions hands out these files for 14 days, as `desktop-stick`.

## What is missing

- Discord and Steam. They may not be handed out with this system, which has to fetch them from their makers.
- The time zone, which is UTC, and setting the clock from the network.
- Newer versions of Firefox and the other programs.
