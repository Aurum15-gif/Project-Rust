//! Shows the desktop on the screen, and gives it the mouse and the keyboard.
//!
//! `XDG_RUNTIME_DIR` is the directory for the socket of apps, whose name is `WAYLAND_DISPLAY` or
//! else `wayland-0`. `HOME` is where the user's own apps are described.
//!
//! The status at the end tells what someone chose in the launcher: 10 turns the computer off, and
//! 11 restarts it. That is up to who started the desktop, because its user may not do it.

mod devices;
mod screen;

use std::error::Error;
use std::process::ExitCode;
use std::time::Duration;

use desktop::{Desktop, End, apps};
use smithay::reexports::calloop::generic::Generic;
use smithay::reexports::calloop::{EventLoop, Interest, Mode, PostAction};
use smithay::reexports::wayland_server::Display;
use smithay::wayland::socket::ListeningSocketSource;

use devices::Devices;
use screen::Screen;

/// The time since the computer started, as the kernel gives it to events.
fn now() -> Duration {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: the call only fills the record.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time) };
    Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
}

/// Show the time and the date, and tell for how long they are right.
fn set_clock(desktop: &mut Desktop) -> Duration {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    // SAFETY: a record of numbers and one pointer can be all zero, and the calls only fill it.
    let time = unsafe {
        let mut time: libc::tm = std::mem::zeroed();
        let seconds = libc::time(std::ptr::null_mut());
        libc::localtime_r(&seconds, &mut time);
        time
    };
    let month = MONTHS.get(time.tm_mon as usize).unwrap_or(&"");
    desktop.set_clock(&format!("{:02}:{:02}", time.tm_hour, time.tm_min), &format!("{} {month} {}", time.tm_mday, time.tm_year + 1900));
    Duration::from_secs(60_u64.saturating_sub(time.tm_sec as u64).max(1))
}

fn main() -> Result<ExitCode, Box<dyn Error>> {
    let mut screen = Screen::open()?;
    let mut events: EventLoop<'static, Desktop> = EventLoop::try_new()?;
    let handle = events.handle();
    let display: Display<Desktop> = Display::new()?;
    let name = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".into());
    let mut desktop = Desktop::new(&display, screen.size(), screen.rate(), &apps::directories(), &name)?;

    handle.insert_source(Generic::new(display, Interest::READ, Mode::Level), |_, display, desktop| {
        // SAFETY: the display stays in this source for as long as that exists.
        unsafe { display.get_mut() }.dispatch_clients(desktop)?;
        Ok(PostAction::Continue)
    }).map_err(|error| error.error)?;
    handle.insert_source(ListeningSocketSource::with_name(&name)?, |stream, _, desktop| {
        if let Err(error) = desktop.connect(stream) {
            eprintln!("An app cannot connect: {error}");
        }
    }).map_err(|error| error.error)?;
    let devices = Devices::start(&handle)?;
    if let Err(error) = desktop.start_x(&handle) {
        eprintln!("There is no server for X programs: {error}");
    }

    // Apps draw their next picture when they hear that the last was used, so this sets their pace. The
    // screen itself changes at once.
    let period = Duration::from_secs(1000) / screen.rate().max(1000) as u32;
    let (mut told, mut to_tell) = (Duration::ZERO, false);
    let (mut clock_set, mut clock_right) = (now(), set_clock(&mut desktop));
    loop {
        let before = now();
        let mut wait = (clock_set + clock_right).saturating_sub(before);
        if to_tell {
            wait = wait.min((told + period).saturating_sub(before));
        }
        events.dispatch(wait, &mut desktop)?;
        devices.look(&handle);
        let after = now();
        if after >= clock_set + clock_right {
            (clock_set, clock_right) = (after, set_clock(&mut desktop));
        }
        // Input goes out before anything is drawn.
        desktop.flush();
        if let Some(end) = desktop.ended() {
            return Ok(ExitCode::from(match end {
                End::TurnOff => 10,
                End::Restart => 11,
            }));
        }
        if desktop.changed() {
            screen.draw(&mut desktop)?;
            to_tell = true;
        }
        let time = now();
        if to_tell && time >= told + period {
            (told, to_tell) = (time, false);
            desktop.drawn(time);
            desktop.flush();
        }
    }
}
