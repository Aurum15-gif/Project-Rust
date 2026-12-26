//! The mouse and the keyboard: what is the desktop's own, and what goes to the apps.
//!
//! Nothing here waits, collects movements or changes their speed. The times are those at which the
//! kernel heard of an event, in microseconds.

use smithay::backend::input::{Axis, AxisSource, ButtonState, KeyState};
use smithay::desktop::WindowSurfaceType;
use smithay::desktop::utils::under_from_surface_tree;
use smithay::input::keyboard::{FilterResult, Keycode, Keysym, keysyms};
use smithay::input::pointer::{AxisFrame, ButtonEvent, MotionEvent, RelativeMotionEvent};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Logical, Point, SERIAL_COUNTER, Serial};
use smithay::wayland::compositor::get_parent;
use smithay::wayland::pointer_constraints::{PointerConstraint, with_pointer_constraint};

use crate::desktop::{Desktop, Extent, Hover};
use crate::layout::{self, BarPart, Choice, Edges, End, Part, Rect, TITLE};
use crate::panels::Button;

const LEFT: u32 = 0x110;
/// Two clicks within this many milliseconds are a double click.
const DOUBLE: u32 = 400;
/// A maximized window comes along after the mouse has moved so far.
const PULL: i32 = 8;

/// What the mouse holds.
#[derive(Clone, Copy, Debug)]
pub enum Drag {
    /// A window, by this place in it.
    Window { window: u32, by: Point<f64, Logical> },
    /// The edges of a window that had this place when the mouse was at `from`.
    Edges { window: u32, edges: Edges, before: Rect, from: Point<f64, Logical> },
}

/// What is under the mouse.
enum Under {
    Launcher(Option<Choice>),
    Bar(BarPart),
    /// The app's own surface, and where it begins.
    Surface(u32, WlSurface, Point<f64, Logical>),
    /// A menu of an X program.
    Floating(WlSurface, Point<f64, Logical>),
    Frame(u32, Part),
    Nothing,
}

/// What a key does on the desktop.
enum Action {
    Launcher,
    Switch(bool),
    Close,
    Type(Keysym, Option<char>),
    /// It only ends what it did.
    Nothing,
}

fn milliseconds(time: u64) -> u32 {
    (time / 1000) as u32
}

impl Desktop {
    pub(crate) fn on_screen(&self, point: Point<f64, Logical>) -> Point<f64, Logical> {
        (point.x.clamp(0.0, f64::from(self.screen.w - 1)), point.y.clamp(0.0, f64::from(self.screen.h - 1))).into()
    }

    fn under(&self) -> Under {
        let covered = self.front().is_some_and(|window| window.extent == Extent::Fullscreen);
        if self.launcher.is_some() {
            let rows = self.found_apps().len();
            if layout::menu(self.screen, rows).contains(self.mouse.to_i32_floor()) {
                return Under::Launcher(layout::menu_part(self.screen, rows, self.mouse));
            }
        }
        if (!covered || self.launcher.is_some()) && let Some(part) = layout::bar_part(self.screen, self.bar_apps().len(), self.mouse) {
            return Under::Bar(part);
        }
        let within = |surface: &WlSurface, origin: Point<f64, Logical>| under_from_surface_tree(surface, self.mouse - origin, (0, 0), WindowSurfaceType::ALL);
        for floating in self.floating.iter().rev() {
            let origin = floating.window.geometry().loc.to_f64();
            if let Some((surface, place)) = floating.surface.as_ref().and_then(|surface| within(surface, origin)) {
                return Under::Floating(surface, origin + place.to_f64());
            }
        }
        for window in self.windows.iter().rev().filter(|window| window.visible()) {
            let origin = window.origin().to_f64();
            let under = match &window.x_surface {
                Some(surface) => within(surface, origin),
                None => window.window.surface_under(self.mouse - origin, WindowSurfaceType::ALL),
            };
            if let Some((surface, place)) = under {
                return Under::Surface(window.number, surface, origin + place.to_f64());
            }
            let fixed = window.extent != Extent::Free;
            if let Some(part) = layout::part(window.place, window.has_title(), fixed, self.mouse) {
                return Under::Frame(window.number, part);
            }
        }
        Under::Nothing
    }

    /// The mouse has moved by this much.
    pub fn mouse_moved(&mut self, by: (f64, f64), time: u64) {
        let pointer = self.pointer.clone();
        let by: Point<f64, Logical> = by.into();
        let focus = pointer.current_focus();
        let (mut held, mut kept) = (false, false);
        if let Some(surface) = &focus {
            with_pointer_constraint(surface, &pointer, |constraint| if let Some(constraint) = constraint.filter(|constraint| constraint.is_active()) {
                match *constraint {
                    PointerConstraint::Locked(_) => held = true,
                    PointerConstraint::Confined(_) => kept = true,
                }
            });
        }
        let old = self.mouse;
        if !held {
            self.mouse = self.on_screen(old + by);
        }
        let mut under = self.app_under();
        if kept && under.as_ref().map(|(surface, _)| surface) != focus.as_ref() {
            self.mouse = old;
            under = self.app_under();
        }
        // An app is not told how the mouse left it. The server for X programs would move its own mouse
        // by that after the mouse has entered the next window.
        let stays = under.as_ref().map(|(surface, _)| surface) == focus.as_ref();
        if self.drag.is_none() && (held || stays || pointer.is_grabbed()) {
            pointer.relative_motion(self, under.clone(), &RelativeMotionEvent { delta: by, delta_unaccel: by, utime: time });
        }
        if !held && self.mouse != old {
            self.changed = true;
            self.follow_mouse(under, milliseconds(time));
        }
        pointer.frame(self);
    }

    fn follow_mouse(&mut self, mut under: Option<(WlSurface, Point<f64, Logical>)>, time: u32) {
        let mouse = self.mouse;
        match self.drag {
            Some(Drag::Window { window, by }) => {
                under = None;
                self.move_window(window, by);
            }
            Some(Drag::Edges { window, edges, before, from }) => {
                under = None;
                self.pull(window, edges, before, (mouse - from).to_i32_round());
            }
            None => self.look_under(),
        }
        let pointer = self.pointer.clone();
        pointer.motion(self, under.clone(), &MotionEvent { location: mouse, serial: SERIAL_COUNTER.next_serial(), time });
        self.hold_or_free_mouse();
    }

    /// An app can hold the mouse in place, or in its window, only while that is at the front.
    pub(crate) fn hold_or_free_mouse(&mut self) {
        let pointer = self.pointer.clone();
        let Some(surface) = pointer.current_focus() else { return };
        let mut root = surface.clone();
        while let Some(parent) = get_parent(&root) {
            root = parent;
        }
        let front = self.launcher.is_none() && self.front().and_then(|window| window.surface()) == Some(root);
        with_pointer_constraint(&surface, &pointer, |constraint| match constraint {
            Some(constraint) if front && !constraint.is_active() => constraint.activate(),
            Some(constraint) if !front && constraint.is_active() => constraint.deactivate(),
            _ => {}
        });
    }

    fn app_under(&self) -> Option<(WlSurface, Point<f64, Logical>)> {
        match self.under() {
            Under::Surface(_, surface, place) | Under::Floating(surface, place) => Some((surface, place)),
            _ => None,
        }
    }

    /// Something else may be under the mouse now, although it has not moved.
    pub(crate) fn point_again(&mut self) {
        if self.drag.is_some() {
            return;
        }
        let under = self.app_under();
        self.look_under();
        let pointer = self.pointer.clone();
        if pointer.is_grabbed() || pointer.current_focus() == under.as_ref().map(|(surface, _)| surface.clone()) {
            return;
        }
        // No event of the mouse has caused this, so it takes the time of the last one.
        let time = self.last_click.map_or(0, |(_, time)| time);
        pointer.motion(self, under, &MotionEvent { location: self.mouse, serial: SERIAL_COUNTER.next_serial(), time });
        pointer.frame(self);
    }

    fn look_under(&mut self) {
        let mut hover = Hover::default();
        match self.under() {
            Under::Launcher(Some(choice)) => {
                if let Some(launcher) = &mut self.launcher && launcher.chosen != choice {
                    launcher.chosen = choice;
                    self.changed = true;
                }
            }
            Under::Bar(BarPart::App(app)) => hover.bar = Some(app),
            Under::Frame(window, Part::Edge(edges)) => {
                hover.edges = Some(edges);
                let _ = window;
            }
            Under::Frame(window, part) => hover.button = Button::of(part).map(|button| (window, button)),
            _ => {}
        }
        self.changed |= self.hover != hover;
        self.hover = hover;
    }

    fn move_window(&mut self, number: u32, by: Point<f64, Logical>) {
        let area = self.work_area();
        let mouse = self.mouse;
        let Some(window) = self.windows.iter_mut().find(|window| window.number == number) else { return };
        let loc = (mouse - by).to_i32_round();
        if window.extent == Extent::Free {
            window.pulled = None;
            window.place = layout::keep_reachable(Rect::new(loc, window.place.size), area);
            return;
        }
        // The mouse pulls the window out of its place, and then holds the middle of its title bar.
        let held: Point<f64, Logical> = (f64::from(window.before.size.w / 2), f64::from(-TITLE / 2)).into();
        let moved = loc - window.place.loc;
        if by != held && moved.x.abs().max(moved.y.abs()) < PULL {
            return;
        }
        window.before.loc = (mouse - held).to_i32_round();
        if by != held {
            self.drag = Some(Drag::Window { window: number, by: held });
            self.extend(number, Extent::Free);
        }
    }

    /// Let the mouse hold this window where it is now.
    pub(crate) fn begin_move(&mut self, number: u32) {
        if let Some(window) = self.windows.iter().find(|window| window.number == number && window.extent != Extent::Fullscreen) {
            self.drag = Some(Drag::Window { window: number, by: self.mouse - window.place.loc.to_f64() });
        }
    }

    /// The app does not get the rest of what began with this click.
    pub(crate) fn take_from_app(&mut self, serial: Serial) {
        let pointer = self.pointer.clone();
        pointer.unset_grab(self, serial, 0);
    }

    /// A button of the mouse, with its number from the kernel.
    pub fn mouse_button(&mut self, button: u32, pressed: bool, time: u64) {
        let time = milliseconds(time);
        let pointer = self.pointer.clone();
        let serial = SERIAL_COUNTER.next_serial();
        let state = if pressed { ButtonState::Pressed } else { ButtonState::Released };
        if pressed && self.drag.is_none() {
            self.press(button, time);
        }
        pointer.button(self, &ButtonEvent { serial, time, button, state });
        if !pressed && button == LEFT && self.drag.take().is_some() {
            self.point_again();
        }
        pointer.frame(self);
    }

    fn press(&mut self, button: u32, time: u32) {
        let left = button == LEFT;
        match self.under() {
            Under::Launcher(choice) => {
                if let Some(choice) = choice.filter(|_| left) {
                    self.take(choice);
                }
            }
            Under::Bar(BarPart::Launcher) if left => self.toggle_launcher(),
            Under::Bar(BarPart::App(number)) if left => self.choose(number),
            Under::Bar(_) | Under::Floating(..) | Under::Nothing => self.close_launcher(),
            Under::Surface(window, ..) => self.bring(window),
            Under::Frame(window, part) => {
                self.bring(window);
                if left {
                    self.press_frame(window, part, time);
                }
            }
        }
    }

    /// Do what was chosen in the launcher.
    fn take(&mut self, choice: Choice) {
        match choice {
            Choice::App(row) => if let Some(app) = self.found_apps().get(row) {
                self.start(*app);
            },
            Choice::End(end) => self.wish_end(end),
        }
    }

    fn bring(&mut self, window: u32) {
        self.close_launcher();
        if self.front().map(|front| front.number) != Some(window) {
            self.activate(window);
        }
    }

    fn press_frame(&mut self, window: u32, part: Part, time: u32) {
        match part {
            Part::Close => self.close(window),
            Part::Minimize => self.minimize(window),
            Part::Maximize => self.toggle_maximized(window),
            Part::Title => {
                let twice = self.last_click.is_some_and(|(before, then)| before == window && time.wrapping_sub(then) < DOUBLE);
                self.last_click = (!twice).then_some((window, time));
                if twice {
                    self.toggle_maximized(window);
                } else {
                    self.begin_move(window);
                }
            }
            Part::Edge(edges) => {
                if let Some(before) = self.windows.iter().find(|shown| shown.number == window).map(|shown| shown.place) {
                    self.drag = Some(Drag::Edges { window, edges, before, from: self.mouse });
                }
            }
            Part::Contents => {}
        }
    }

    /// A click on an app of the taskbar starts it, shows its windows in turn, or hides its only one.
    fn choose(&mut self, number: usize) {
        let Some((app, windows)) = self.bar_apps().into_iter().nth(number) else { return };
        self.close_launcher();
        let front = self.front().map(|window| window.number);
        match (windows.as_slice(), front.and_then(|front| windows.iter().position(|window| *window == front))) {
            ([], _) => self.start(app),
            ([only], Some(_)) => self.minimize(*only),
            (_, Some(place)) => self.activate(windows[(place + 1) % windows.len()]),
            (_, None) => {
                let latest = self.windows.iter().rev().map(|window| window.number).find(|window| windows.contains(window));
                self.activate(latest.unwrap_or(windows[0]));
            }
        }
    }

    /// The wheel, in 120ths of a step down and to the right.
    pub fn wheel(&mut self, down: i32, right: i32, time: u64) {
        let mut frame = AxisFrame::new(milliseconds(time)).source(AxisSource::Wheel);
        for (axis, steps) in [(Axis::Vertical, down), (Axis::Horizontal, right)] {
            if steps != 0 {
                frame = frame.value(axis, f64::from(steps) / 8.0).v120(axis, steps);
            }
        }
        let pointer = self.pointer.clone();
        pointer.axis(self, frame);
        pointer.frame(self);
    }

    /// A key, with its number from the kernel.
    pub fn key(&mut self, number: u32, pressed: bool, time: u64) {
        let keyboard = self.keyboard.clone();
        let state = if pressed { KeyState::Pressed } else { KeyState::Released };
        let action = keyboard.input(self, Keycode::new(number + 8), state, SERIAL_COUNTER.next_serial(), milliseconds(time), |desktop, held, key| {
            let symbol = key.modified_sym();
            if !pressed {
                if !held.alt {
                    desktop.switching = None;
                }
                let own = desktop.own_keys.iter().position(|own| *own == number).map(|place| desktop.own_keys.swap_remove(place));
                return if own.is_some() { FilterResult::Intercept(Action::Nothing) } else { FilterResult::Forward };
            }
            let action = match symbol.raw() {
                keysyms::KEY_Super_L | keysyms::KEY_Super_R => Action::Launcher,
                keysyms::KEY_Tab if held.alt => Action::Switch(false),
                keysyms::KEY_ISO_Left_Tab if held.alt => Action::Switch(true),
                keysyms::KEY_F4 if held.alt => Action::Close,
                _ if desktop.launcher.is_some() && !symbol.is_modifier_key() => Action::Type(symbol, symbol.key_char()),
                _ => return FilterResult::Forward,
            };
            desktop.own_keys.push(number);
            FilterResult::Intercept(action)
        });
        match action {
            Some(Action::Launcher) => self.toggle_launcher(),
            Some(Action::Switch(back)) => self.switch(back),
            Some(Action::Close) => {
                if let Some(window) = self.front().map(|window| window.number) {
                    self.close(window);
                }
            }
            Some(Action::Type(symbol, letter)) => self.type_in_launcher(symbol, letter),
            Some(Action::Nothing) | None => {}
        }
    }

    fn switch(&mut self, back: bool) {
        let (windows, place) = self.switching.take().unwrap_or_else(|| {
            (self.windows.iter().rev().filter(|window| window.mapped).map(|window| window.number).collect(), 0)
        });
        if windows.is_empty() {
            return;
        }
        let place = (place + if back { windows.len() - 1 } else { 1 }) % windows.len();
        self.activate(windows[place]);
        self.switching = Some((windows, place));
    }

    fn type_in_launcher(&mut self, symbol: Keysym, letter: Option<char>) {
        let rows = self.found_apps().len().min(layout::MENU_ROWS);
        let Some(launcher) = &mut self.launcher else { return };
        self.changed = true;
        match symbol.raw() {
            keysyms::KEY_Escape => self.close_launcher(),
            keysyms::KEY_Return | keysyms::KEY_KP_Enter => {
                let chosen = launcher.chosen;
                self.take(chosen);
            }
            // The ways to end follow after the apps.
            keysyms::KEY_Down => launcher.chosen = match launcher.chosen {
                Choice::App(row) if row + 1 < rows => Choice::App(row + 1),
                Choice::App(_) => Choice::End(End::TurnOff),
                Choice::End(_) => Choice::End(End::Restart),
            },
            keysyms::KEY_Up => launcher.chosen = match launcher.chosen {
                Choice::App(row) => Choice::App(row.saturating_sub(1)),
                Choice::End(End::Restart) => Choice::End(End::TurnOff),
                Choice::End(End::TurnOff) => Choice::App(rows.saturating_sub(1)),
            },
            keysyms::KEY_BackSpace => {
                launcher.typed.pop();
                launcher.chosen = Choice::App(0);
            }
            _ => if let Some(letter) = letter.filter(|letter| !letter.is_control()) {
                launcher.typed.push(letter);
                launcher.chosen = Choice::App(0);
            }
        }
    }
}
