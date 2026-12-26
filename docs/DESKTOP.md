# The desktop

`desktop/` is one Rust program: the Wayland compositor, the taskbar and the launcher. It uses
[Smithay](https://github.com/Smithay/smithay) for the protocol. Its design follows
[VISION.md](VISION.md). It is a normal Linux program and does not depend on the kernel's code.

`project-rust-desktop` needs a user who may use `/dev/dri/card0` and `/dev/input`. `XDG_RUNTIME_DIR` has to
be set, and `WAYLAND_DISPLAY` names the socket for apps. `make desktop` tests and builds it in a container
with Debian 12, because a program does not run with an older C library than the one that it was built with.

## What it looks like

A taskbar of 48 pixels at the bottom has the launcher's button, the pinned apps (Firefox, Discord and
Steam, if installed), other open apps, and the clock. An orange line marks the app at the front, and
a short gray one other open apps. Windows have a title bar of 32 pixels with buttons to minimize,
maximize and close. Nothing is animated or transparent. The font is Inter.

## How it is used

| Input | What happens |
|---|---|
| Super key or the first button | Opens the launcher; typing finds an app, Enter starts it, Escape closes it |
| Click on an app in the taskbar | Starts it, brings its window to the front, or minimizes that |
| Drag a title bar | Moves the window; a maximized one becomes small again first |
| Double click on a title bar | Maximizes the window or makes it small again |
| Drag an edge or a corner | Changes the size; 8 pixels outside of the window count too |
| Alt+Tab, with Shift backwards | Goes to the next window |
| "Turn off" or "Restart" in the launcher | Closes all windows, then ends (see below) |
| Alt+F4 | Asks the window at the front to close |

## Turning off

The last row of the launcher has "Turn off" and "Restart". Both ask every window to close, and the
desktop ends as soon as none is left. An app with unsaved work can ask what to do with it. If a window
stays, choosing it again ("Turn off now") does not wait any more. After a minute, or when another app is started, the
wish is forgotten.

The desktop's user may not turn the computer off. The desktop ends with the status 10 for off and
11 for restarting, and who started it does the rest, as root.

## Rules for changes

- `layout.rs` knows where everything is, with numbers only. Drawing and input both use it, so a button
  is where it is drawn.
- `Desktop` knows nothing of screens and devices. `mouse_moved`, `mouse_button`, `wheel` and `key` take
  input, and `elements` lists what to draw, front to back.
- `main.rs`, `screen.rs` and `devices.rs` connect it to the screen, the time and the devices. They use the
  kernel directly, without libinput, libseat or libdrm.
- `x.rs` is the window manager for X programs. Xwayland is their server; it starts with the desktop and
  again if it ends. Newer versions say with a protocol which surface belongs to which window, and Debian
  12's only by a number, so both ways are needed. `make desktop` tests the second and a newer Linux the first.
- An app hears of a key's release only if it heard of the press.
- Only the app at the front can hold the mouse in place, and only while the launcher is closed.

## Latency

- Every event goes to its app at once and as it came: no acceleration, and no collecting until the
  next picture. The time of the event is the one of the device.
- Buttons act when they are pressed, not when they are released.
- One picture is in memory. Whatever has changed is drawn into it at once, and only that part goes to
  the screen, without waiting for a second picture or the next refresh. Apps are asked for their next
  picture once per refresh.
- Panels and titles are drawn once and kept until they change.
- An app at full screen has nothing above it but a mouse pointer, so its picture can go to the screen directly.

## Tests

`make check-desktop` opens windows of test apps over real connections in one process, moves the
mouse, presses keys and compares pixels. One of the apps is an X program, with a real Xwayland. `DESKTOP_PICTURE=screen.ppm cargo test` in `desktop/` also
saves a picture to look at. `make debian-test` uses the whole program ([DEBIAN_TEST.md](DEBIAN_TEST.md)).
