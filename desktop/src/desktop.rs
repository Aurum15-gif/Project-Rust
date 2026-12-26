//! What the desktop knows, and how it starts.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use fontdue::Font;
use smithay::desktop::utils::send_frames_surface_tree;
use smithay::desktop::{PopupManager, Window};
use smithay::input::keyboard::{KeyboardHandle, XkbConfig};
use smithay::input::pointer::{CursorImageStatus, PointerHandle};
use smithay::input::{Seat, SeatState};
use smithay::output::{Mode, Output, PhysicalProperties, Subpixel};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::{Client, Display, DisplayHandle};
use smithay::utils::{Logical, Point, SERIAL_COUNTER, Size, Transform};
use smithay::wayland::compositor::CompositorState;
use smithay::wayland::cursor_shape::CursorShapeManagerState;
use smithay::wayland::output::OutputManagerState;
use smithay::wayland::pointer_constraints::PointerConstraintsState;
use smithay::wayland::relative_pointer::RelativePointerManagerState;
use smithay::wayland::selection::data_device::DataDeviceState;
use smithay::wayland::selection::primary_selection::PrimarySelectionState;
use smithay::wayland::shell::kde::decoration::KdeDecorationState;
use smithay::wayland::shell::xdg::XdgShellState;
use smithay::wayland::shell::xdg::decoration::XdgDecorationState;
use smithay::wayland::shm::ShmState;
use smithay::wayland::viewporter::ViewporterState;
use smithay::reexports::wayland_protocols_misc::server_decoration::server::org_kde_kwin_server_decoration_manager::Mode as KdeMode;

use crate::apps::{self, App};
use crate::canvas::{self, Canvas};
use crate::clients::ClientState;
use crate::drawing::Looks;
use crate::ending::Ending;
use crate::focus::Focus;
use crate::input::Drag;
use crate::layout::{self, Choice, Edges, Rect};
use crate::panels::Button;
use crate::x::{Floating, XPrograms};

/// The apps that are always on the taskbar, if they are installed.
const PINNED: [&str; 4] = ["firefox-esr", "firefox", "discord", "steam"];

/// How a window lies on the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Extent {
    #[default]
    Free,
    Maximized,
    Fullscreen,
}

pub struct Shown {
    pub number: u32,
    pub window: Window,
    /// The surface of an X program's window, once it has one.
    pub x_surface: Option<WlSurface>,
    /// The place of the contents, without the title bar.
    pub place: Rect,
    pub extent: Extent,
    /// The place to go back to.
    pub before: Rect,
    /// The edges that were pulled, and the place before.
    pub pulled: Option<(Edges, Rect)>,
    pub title: String,
    pub app: String,
    /// Whether the title bar comes from here.
    pub framed: bool,
    pub minimized: bool,
    /// Whether it has contents.
    pub mapped: bool,
}

impl Shown {
    pub fn visible(&self) -> bool {
        self.mapped && !self.minimized
    }

    pub fn has_title(&self) -> bool {
        self.framed && self.extent != Extent::Fullscreen
    }

    /// Where the surface begins. It can have a shadow around the window.
    pub fn origin(&self) -> Point<i32, Logical> {
        if self.window.is_x11() { self.place.loc } else { self.place.loc - self.window.geometry().loc }
    }

    pub fn surface(&self) -> Option<WlSurface> {
        self.window.toplevel().map(|toplevel| toplevel.wl_surface().clone()).or_else(|| self.x_surface.clone())
    }

    fn focus(&self) -> Option<Focus> {
        match self.window.x11_surface() {
            Some(window) => self.x_surface.clone().map(|surface| Focus::X(window.clone(), surface)),
            None => self.surface().map(Focus::Surface),
        }
    }
}

/// The open launcher.
pub struct Launcher {
    pub typed: String,
    pub chosen: Choice,
}

/// What of the desktop's own parts the mouse is over.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hover {
    pub button: Option<(u32, Button)>,
    pub bar: Option<usize>,
    pub edges: Option<Edges>,
}

pub struct Protocols {
    pub compositor: CompositorState,
    pub shell: XdgShellState,
    pub shm: ShmState,
    pub data: DataDeviceState,
    pub selection: PrimarySelectionState,
    pub kde: KdeDecorationState,
    pub seats: SeatState<Desktop>,
}

pub struct Desktop {
    pub(crate) display: DisplayHandle,
    pub(crate) protocols: Protocols,
    pub(crate) output: Output,
    pub(crate) seat: Seat<Desktop>,
    pub(crate) keyboard: KeyboardHandle<Desktop>,
    pub(crate) pointer: PointerHandle<Desktop>,
    pub(crate) popups: PopupManager,
    pub(crate) screen: Size<i32, Logical>,
    /// From the lowest to the highest.
    pub(crate) windows: Vec<Shown>,
    /// Menus and the like of X programs, which place them themselves. They are above all windows.
    pub(crate) floating: Vec<Floating>,
    pub(crate) last_number: u32,
    /// Surfaces that leave their title bar to the desktop, by the older protocol.
    pub(crate) kde_framed: Vec<WlSurface>,
    pub(crate) mouse: Point<f64, Logical>,
    pub(crate) cursor: CursorImageStatus,
    pub(crate) hover: Hover,
    pub(crate) drag: Option<Drag>,
    pub(crate) last_click: Option<(u32, u32)>,
    pub(crate) launcher: Option<Launcher>,
    pub(crate) ending: Option<Ending>,
    /// The windows that Alt and Tab go through, and the current one.
    pub(crate) switching: Option<(Vec<u32>, usize)>,
    /// The pressed keys that the apps do not know of.
    pub(crate) own_keys: Vec<u32>,
    pub(crate) apps: Vec<App>,
    pub(crate) pictures: Vec<Canvas>,
    pub(crate) clock: [String; 2],
    pub(crate) font: Font,
    pub(crate) looks: Looks,
    pub(crate) changed: bool,
    /// The name of the socket for apps.
    pub(crate) socket: String,
    pub(crate) x: XPrograms,
}

impl Desktop {
    /// A desktop for a screen of this size and rate, in thousandths of a hertz. It offers the apps that
    /// `shared` describes, and gives them the name of the socket.
    pub fn new(display: &Display<Desktop>, screen: (i32, i32), rate: i32, shared: &[PathBuf], socket: &str) -> Result<Desktop, String> {
        let handle = display.handle();
        let font = canvas::font()?;
        let mut seats = SeatState::new();
        let mut seat = seats.new_wl_seat(&handle, "seat0");
        // The layout of the keys comes from the variables XKB_DEFAULT_LAYOUT and so on.
        let keyboard = seat.add_keyboard(XkbConfig::default(), 300, 40).map_err(|error| error.to_string())?;
        let pointer = seat.add_pointer();
        let output = Output::new("screen".into(), PhysicalProperties {
            size: (0, 0).into(), subpixel: Subpixel::Unknown, make: "Project Rust".into(), model: "screen".into(),
        });
        let mode = Mode { size: screen.into(), refresh: rate };
        output.create_global::<Desktop>(&handle);
        output.change_current_state(Some(mode), Some(Transform::Normal), None, Some((0, 0).into()));
        output.set_preferred(mode);
        let protocols = Protocols {
            compositor: CompositorState::new::<Desktop>(&handle),
            shell: XdgShellState::new::<Desktop>(&handle),
            shm: ShmState::new::<Desktop>(&handle, []),
            data: DataDeviceState::new::<Desktop>(&handle),
            selection: PrimarySelectionState::new::<Desktop>(&handle),
            kde: KdeDecorationState::new::<Desktop>(&handle, KdeMode::Server),
            seats,
        };
        // These need nothing after they have started.
        XdgDecorationState::new::<Desktop>(&handle);
        CursorShapeManagerState::new::<Desktop>(&handle);
        ViewporterState::new::<Desktop>(&handle);
        RelativePointerManagerState::new::<Desktop>(&handle);
        PointerConstraintsState::new::<Desktop>(&handle);
        OutputManagerState::new_with_xdg_output::<Desktop>(&handle);
        let apps = apps::installed(shared);
        let pictures = apps.iter().map(|app| {
            app.picture(shared).and_then(|path| Canvas::read_icon(&path)).unwrap_or_else(|| Canvas::letter_icon(&font, &app.name))
        }).collect();
        Ok(Desktop {
            display: handle, protocols, output, seat, keyboard, pointer, popups: PopupManager::default(), screen: screen.into(),
            windows: Vec::new(), floating: Vec::new(), last_number: 0, kde_framed: Vec::new(), mouse: (f64::from(screen.0) / 2.0, f64::from(screen.1) / 2.0).into(),
            cursor: CursorImageStatus::default_named(), hover: Hover::default(), drag: None, last_click: None, launcher: None,
            ending: None, switching: None, own_keys: Vec::new(), apps, pictures, clock: Default::default(), font, looks: Looks::default(), changed: true, socket: socket.into(), x: XPrograms::new(display),
        })
    }

    /// Let an app that has connected take part.
    pub fn connect(&mut self, stream: std::os::unix::net::UnixStream) -> std::io::Result<Client> {
        self.display.insert_client(stream, Arc::new(ClientState::default()))
    }

    /// Whether the screen has to be drawn again.
    pub fn changed(&self) -> bool {
        self.changed
    }

    /// The time and date to show.
    pub fn set_clock(&mut self, time: &str, date: &str) {
        let clock = [time.into(), date.into()];
        self.changed |= self.clock != clock;
        self.clock = clock;
    }

    /// Clean up after apps that have ended, and send what is waiting.
    pub fn flush(&mut self) {
        self.popups.cleanup();
        self.settle_x();
        let _ = self.display.flush_clients();
    }

    /// Tell the apps that their pictures were used, so that they draw the next.
    pub fn drawn(&mut self, time: Duration) {
        for shown in self.windows.iter().filter(|shown| shown.visible()) {
            match &shown.x_surface {
                Some(surface) => send_frames_surface_tree(surface, &self.output, time, None, |_, _| Some(self.output.clone())),
                None => shown.window.send_frame(&self.output, time, None, |_, _| Some(self.output.clone())),
            }
        }
        for surface in self.floating.iter().filter_map(|floating| floating.surface.as_ref()) {
            send_frames_surface_tree(surface, &self.output, time, None, |_, _| Some(self.output.clone()));
        }
        if let CursorImageStatus::Surface(surface) = &self.cursor {
            send_frames_surface_tree(surface, &self.output, time, None, |_, _| Some(self.output.clone()));
        }
    }

    pub(crate) fn work_area(&self) -> Rect {
        layout::work_area(self.screen)
    }

    /// The numbers of the apps on the taskbar with their windows: first those that are always there.
    pub(crate) fn bar_apps(&self) -> Vec<(usize, Vec<u32>)> {
        let mut shown: Vec<(usize, Vec<u32>)> = PINNED.iter()
            .filter_map(|id| self.apps.iter().position(|app| app.id == *id)).map(|app| (app, Vec::new())).collect();
        let mut windows: Vec<&Shown> = self.windows.iter().filter(|window| window.mapped).collect();
        windows.sort_by_key(|window| window.number);
        for window in windows {
            let Some(app) = self.apps.iter().position(|app| app.owns(&window.app)) else {
                // Beyond the list, so that it has no picture of an app.
                shown.push((self.apps.len() + window.number as usize, vec![window.number]));
                continue;
            };
            match shown.iter_mut().find(|(number, _)| *number == app) {
                Some((_, windows)) => windows.push(window.number),
                None => shown.push((app, vec![window.number])),
            }
        }
        shown
    }

    /// The installed apps with the typed text in their name.
    pub(crate) fn found_apps(&self) -> Vec<usize> {
        let typed = self.launcher.as_ref().map(|launcher| launcher.typed.to_lowercase()).unwrap_or_default();
        let mut found: Vec<usize> = (0..self.apps.len()).filter(|app| self.apps[*app].name.to_lowercase().contains(&typed)).collect();
        // Those that begin with it come first.
        found.sort_by_key(|app| !self.apps[*app].name.to_lowercase().starts_with(&typed));
        found
    }

    pub(crate) fn start(&mut self, app: usize) {
        self.close_launcher();
        self.ending = None;
        let Some(app) = self.apps.get(app) else { return };
        let [program, arguments @ ..] = app.command.as_slice() else { return };
        let mut command = Command::new(program);
        if let Some(display) = self.x.display {
            command.env("DISPLAY", format!(":{display}"));
        }
        let started = command.args(arguments).stdin(Stdio::null())
            .env("WAYLAND_DISPLAY", &self.socket).env("XDG_SESSION_TYPE", "wayland").env("MOZ_ENABLE_WAYLAND", "1").spawn();
        match started {
            // Someone has to hear of its end.
            Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
            Err(error) => eprintln!("{} does not start: {error}", app.name),
        }
    }

    pub(crate) fn close_launcher(&mut self) {
        if self.launcher.take().is_some() {
            self.changed = true;
            self.hold_or_free_mouse();
        }
    }

    pub(crate) fn toggle_launcher(&mut self) {
        self.launcher = if self.launcher.is_some() { None } else { Some(Launcher { typed: String::new(), chosen: Choice::App(0) }) };
        self.changed = true;
        self.hold_or_free_mouse();
    }

    /// Bring this window to the front, and let it have the keys.
    pub(crate) fn activate(&mut self, number: u32) {
        let Some(place) = self.windows.iter().position(|window| window.number == number) else { return };
        let mut window = self.windows.remove(place);
        window.minimized = false;
        if let Some(surface) = window.window.x11_surface() {
            self.x.raise(surface);
        }
        self.windows.push(window);
        self.close_launcher();
        self.focus_front();
    }

    /// The highest visible window has the keys.
    pub(crate) fn focus_front(&mut self) {
        let front = self.windows.iter().rfind(|window| window.visible()).map(|window| window.number);
        let mut surface = None;
        for window in &self.windows {
            let active = Some(window.number) == front;
            if active {
                surface = window.focus();
            }
            if window.window.set_activated(active) && let Some(toplevel) = window.window.toplevel() {
                toplevel.send_pending_configure();
            }
        }
        let keyboard = self.keyboard.clone();
        if keyboard.current_focus() != surface {
            keyboard.set_focus(self, surface, SERIAL_COUNTER.next_serial());
        }
        self.changed = true;
        self.point_again();
        self.hold_or_free_mouse();
    }

    pub(crate) fn front(&self) -> Option<&Shown> {
        self.windows.iter().rfind(|window| window.visible())
    }
}
