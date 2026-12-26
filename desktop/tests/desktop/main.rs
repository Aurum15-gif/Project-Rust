//! Apps with windows on the desktop, used with a mouse and a keyboard.

mod app;
mod x;

use std::io::Write;
use std::time::{Duration, Instant};

use app::{SCREEN, SIZE, Session, Shared};
use desktop::End;

// Numbers of keys, from the kernel.
const ALT: u32 = 56;
const TAB: u32 = 15;
const F4: u32 = 62;
const SUPER: u32 = 125;
const ENTER: u32 = 28;
const A: u32 = 30;

const BLUE: u32 = 0x3060A0;
const GREEN: u32 = 0x40805A;
const MAXIMIZED: u32 = 1;
const FULLSCREEN: u32 = 2;

/// The place of the first window. The room above the taskbar is 1032 pixels high, and its title bar needs 32.
const FIRST: (i32, i32) = ((SCREEN.0 - SIZE.0) / 2, (1032 - SIZE.1 + 32) / 2);

fn session(name: &str) -> (Shared, Session) {
    let shared = Shared::new(name, &[("firefox-esr", "Firefox", "true"), ("steam", "Steam", "true")]);
    let session = Session::new(&shared.0);
    (shared, session)
}

#[test]
fn a_window_is_moved_maximized_and_closed() {
    let (_shared, mut session) = session("moved");
    let window = session.open("one", "One", BLUE);
    let (x, y) = FIRST;
    assert_eq!(session.windows[window].app.size, SIZE);
    assert_eq!([session.pixel(x, y), session.pixel(x + SIZE.0 - 1, y + SIZE.1 - 1)], [BLUE; 2]);
    assert_ne!(session.pixel(x, y - 1), BLUE);

    // Hold the title bar, and let go somewhere else.
    session.move_to(x + 100, y - 10);
    session.button(true);
    session.move_by(200.0, 50.0);
    session.button(false);
    session.move_by(-300.0, 0.0);
    let (x, y) = (x + 200, y + 50);
    assert_eq!(session.pixel(x, y), BLUE);
    assert_ne!(session.pixel(x - 2, y), BLUE);

    // The button next to the last one.
    session.click(x + SIZE.0 - 72, y - 10);
    assert_eq!(session.windows[window].app.size, (SCREEN.0, 1000));
    assert!(session.windows[window].app.states.contains(&MAXIMIZED));
    assert_eq!([session.pixel(0, 32), session.pixel(1919, 1031)], [BLUE; 2]);
    // Two clicks on the title bar bring it back.
    session.click(500, 10);
    session.click(500, 10);
    assert_eq!(session.windows[window].app.size, SIZE);
    assert_eq!(session.pixel(x, y), BLUE);

    session.click(x + SIZE.0 - 10, y - 10);
    assert!(session.windows[window].app.closing);
    session.windows.clear();
    session.settle();
    assert_ne!(session.pixel(x, y), BLUE);
}

#[test]
fn a_maximized_window_follows_the_mouse() {
    let (_shared, mut session) = session("pulled");
    let window = session.open("one", "One", BLUE);
    session.windows[window].toplevel.set_maximized();
    session.settle();
    session.move_to(300, 10);
    session.button(true);
    session.move_by(3.0, 3.0);
    assert!(session.windows[window].app.states.contains(&MAXIMIZED));
    session.move_by(200.0, 200.0);
    session.move_by(100.0, 0.0);
    session.button(false);
    assert_eq!(session.windows[window].app.size, SIZE);
    // The mouse holds the middle of the title bar.
    let left = 603 - SIZE.0 / 2;
    assert_eq!([session.pixel(left, 229), session.pixel(left + SIZE.0 - 1, 229)], [BLUE; 2]);
    assert_ne!(session.pixel(left - 2, 229), BLUE);
}

#[test]
fn an_edge_follows_the_mouse() {
    let (_shared, mut session) = session("edge");
    let window = session.open("one", "One", BLUE);
    let (x, y) = FIRST;
    session.move_to(x - 4, y + 100);
    session.button(true);
    session.move_by(-50.0, 30.0);
    session.move_by(-50.0, 0.0);
    session.button(false);
    assert_eq!(session.windows[window].app.size, (SIZE.0 + 100, SIZE.1));
    assert_eq!([session.pixel(x - 100, y), session.pixel(x + SIZE.0 - 1, y)], [BLUE; 2]);
    assert_ne!(session.pixel(x + SIZE.0 + 1, y), BLUE);
}

#[test]
fn input_goes_to_one_window() {
    let (_shared, mut session) = session("input");
    let one = session.open("one", "One", BLUE);
    let two = session.open("two", "Two", GREEN);
    let (x, y) = FIRST;
    session.keys(&[A]);
    assert_eq!(session.windows[two].app.keys, [(A, true), (A, false)]);
    assert!(session.windows[one].app.keys.is_empty());

    // The second one covers most of the first, but not its corner.
    assert_eq!([session.pixel(x, y), session.pixel(x + 40, y + 40)], [BLUE, GREEN]);
    session.click(x + 5, y + 6);
    assert_eq!(session.windows[one].app.mouse, Some((5.0, 6.0)));
    assert_eq!(session.windows[one].app.buttons, [(0x110, true), (0x110, false)]);
    assert!(session.windows[one].app.has_keys && !session.windows[two].app.has_keys);
    assert!(session.windows[two].app.buttons.is_empty());
    assert_eq!(session.pixel(x + 40, y + 40), BLUE);

    session.keys(&[ALT, TAB]);
    assert!(session.windows[two].app.has_keys);
    assert_eq!(session.pixel(x + 40, y + 40), GREEN);
    session.keys(&[ALT, F4]);
    assert!(session.windows[two].app.closing && !session.windows[one].app.closing);
}

#[test]
fn the_taskbar_hides_and_shows_a_window() {
    let (_shared, mut session) = session("taskbar");
    session.open("steam", "Steam", BLUE);
    let (x, y) = FIRST;
    // Firefox is first, and Steam second.
    session.click(48 * 2 + 10, 1060);
    assert_ne!(session.pixel(x, y), BLUE);
    assert!(!session.windows[0].app.has_keys);
    session.click(48 * 2 + 10, 1060);
    assert_eq!(session.pixel(x, y), BLUE);
    assert!(session.windows[0].app.has_keys);
}

#[test]
fn a_game_covers_the_screen_and_holds_the_mouse() {
    let (_shared, mut session) = session("game");
    let game = session.open("game", "Game", BLUE);
    session.windows[game].toplevel.set_fullscreen(None);
    session.settle();
    session.move_to(500, 400);
    assert_eq!(session.windows[game].app.size, SCREEN);
    assert!(session.windows[game].app.states.contains(&FULLSCREEN));
    assert_eq!([session.pixel(0, 0), session.pixel(1919, 1079)], [BLUE; 2]);

    session.hold_mouse(game);
    assert!(session.windows[game].app.held);
    session.windows[game].app.movements.clear();
    let mouse = session.windows[game].app.mouse;
    for by in [(3.0, -2.0), (5000.0, 0.0)] {
        session.move_by(by.0, by.1);
    }
    // Every movement arrives as it was, although the pointer stays.
    assert_eq!(session.windows[game].app.movements, [(3.0, -2.0), (5000.0, 0.0)]);
    assert_eq!(session.windows[game].app.mouse, mouse);

    // It goes free as soon as something else comes to the front.
    session.keys(&[SUPER]);
    assert!(!session.windows[game].app.held);
    session.keys(&[SUPER]);
    assert!(session.windows[game].app.held);
    session.open("two", "Two", GREEN);
    let (x, y) = (FIRST.0 + 32 + 10, FIRST.1 + 32 + 10);
    session.click(x, y);
    assert!(!session.windows[game].app.held);
    assert_eq!(session.pixel(x + 50, y), GREEN);
}

#[test]
fn the_launcher_finds_and_starts_an_app() {
    let note = std::env::temp_dir().join(format!("desktop-note-{}", std::process::id()));
    let shared = Shared::new("launcher", &[("b", "Bakery", "false"), ("n", "A note", &format!("sh -c \"echo $WAYLAND_DISPLAY > {0}.new; mv {0}.new {0}\"", note.display()))]);
    let mut session = Session::new(&shared.0);
    let window = session.open("one", "One", BLUE);
    session.keys(&[SUPER]);
    // "not", which only one name has.
    for key in [49, 24, 20, ENTER] {
        session.keys(&[key]);
    }
    assert!(session.windows[window].app.keys.is_empty(), "the app got keys that were for the launcher");
    let end = Instant::now() + Duration::from_secs(30);
    while !note.exists() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
    let text = std::fs::read_to_string(&note).unwrap_or_default();
    let _ = std::fs::remove_file(&note);
    assert_eq!(text, "none\n");
    session.keys(&[A]);
    assert_eq!(session.windows[window].app.keys.len(), 2);
}

#[test]
fn the_computer_turns_off_after_the_windows_have_closed() {
    const DOWN: u32 = 108;
    let (_shared, mut session) = session("ending");
    session.open("one", "One", BLUE);
    session.open("two", "Two", GREEN);
    // Nothing has this name, so Enter chooses nothing.
    session.keys(&[SUPER]);
    for key in [A, A, ENTER] {
        session.keys(&[key]);
    }
    assert!(!session.windows[0].app.closing);
    // The last row of the launcher.
    session.click(20, 1000);
    assert!(session.windows.iter().all(|window| window.app.closing));
    assert_eq!(session.desktop.ended(), None);
    session.windows.pop();
    session.settle();
    assert_eq!(session.desktop.ended(), None);
    session.windows.clear();
    session.settle();
    assert_eq!(session.desktop.ended(), Some(End::TurnOff));

    // Starting an app forgets it. A window that stays does not hold it up the second time, here with
    // the keys: Firefox and Steam come before the two ways to end.
    session.keys(&[SUPER]);
    session.keys(&[ENTER]);
    assert_eq!(session.desktop.ended(), None);
    session.open("one", "One", BLUE);
    for expected in [None, Some(End::Restart)] {
        session.keys(&[SUPER]);
        for key in [DOWN, DOWN, DOWN, ENTER] {
            session.keys(&[key]);
        }
        assert_eq!(session.desktop.ended(), expected);
    }
}

/// A picture for people, if someone asks for one: `DESKTOP_PICTURE=file.ppm cargo test`.
#[test]
fn the_screen_can_be_looked_at() {
    let shared = Shared::new("picture", &[("firefox-esr", "Firefox", "true"), ("discord", "Discord", "true"), ("steam", "Steam", "true"), ("aimlab", "Aim Lab", "true")]);
    let mut session = Session::new(&shared.0);
    session.open("steam", "Steam", 0x1E3A54);
    session.open("firefox-esr", "Project Rust: a new tab", 0xF4F4F6);
    session.keys(&[SUPER]);
    session.move_to(1000, 700);
    let picture = session.picture();
    // The accent color is on the taskbar.
    assert_eq!(picture[(1032 + 15) * SCREEN.0 as usize + 15], 0xE8743B);
    if let Some(path) = std::env::var_os("DESKTOP_PICTURE") {
        let mut file = std::fs::File::create(path).unwrap();
        write!(file, "P6 {} {} 255\n", SCREEN.0, SCREEN.1).unwrap();
        file.write_all(&picture.iter().flat_map(|pixel| pixel.to_be_bytes().into_iter().skip(1)).collect::<Vec<u8>>()).unwrap();
    }
}
