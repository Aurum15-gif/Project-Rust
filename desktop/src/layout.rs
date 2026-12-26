//! Where the parts of the screen are. Everything is a multiple of 8 pixels, for 1920x1080.

use smithay::utils::{Logical, Point, Rectangle, Size};

pub type Rect = Rectangle<i32, Logical>;

/// The height of the taskbar, and the width of each app on it.
pub const BAR: i32 = 48;
/// The height of a title bar.
pub const TITLE: i32 = 32;
/// The width of each button in a title bar.
pub const BUTTON: i32 = 48;
/// So far outside a window its edge can be taken with the mouse.
const GRIP: i32 = 8;
const CLOCK: i32 = 112;
pub const MENU_WIDTH: i32 = 320;
pub const MENU_ROW: i32 = 40;
/// How many apps the launcher shows at once. Typing finds the others.
pub const MENU_ROWS: usize = 12;

/// The sides of a window that follow the mouse.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Edges {
    pub left: bool,
    pub right: bool,
    pub top: bool,
    pub bottom: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Contents,
    Title,
    Minimize,
    Maximize,
    Close,
    Edge(Edges),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BarPart {
    Launcher,
    App(usize),
    Nothing,
}

fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
    Rectangle::new((x, y).into(), (width, height).into())
}

/// The part of the screen for windows.
pub fn work_area(screen: Size<i32, Logical>) -> Rect {
    rect(0, 0, screen.w, screen.h - BAR)
}

pub fn bar(screen: Size<i32, Logical>) -> Rect {
    rect(0, screen.h - BAR, screen.w, BAR)
}

/// The clock, in the taskbar.
pub fn clock(screen: Size<i32, Logical>) -> Rect {
    rect(screen.w - CLOCK, 0, CLOCK, BAR)
}

/// The app with this number, in the taskbar.
pub fn bar_app(number: usize) -> Rect {
    rect(BAR * (number as i32 + 1), 0, BAR, BAR)
}

/// The most apps that the taskbar has room for.
pub fn bar_room(screen: Size<i32, Logical>) -> usize {
    ((screen.w - CLOCK) / BAR - 1).max(0) as usize
}

pub fn bar_part(screen: Size<i32, Logical>, apps: usize, point: Point<f64, Logical>) -> Option<BarPart> {
    let point = point.to_i32_floor();
    if !bar(screen).contains(point) {
        return None;
    }
    let column = (point.x / BAR) as usize;
    Some(match column {
        0 => BarPart::Launcher,
        _ if column <= apps.min(bar_room(screen)) => BarPart::App(column - 1),
        _ => BarPart::Nothing,
    })
}

/// The two ways to end, in the order in which the launcher shows them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum End {
    TurnOff,
    Restart,
}

/// What one can choose in the launcher.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Choice {
    /// The app in this row.
    App(usize),
    End(End),
}

/// The open launcher: a line for what was typed, a row for each app, and the ways to end below a line.
pub fn menu(screen: Size<i32, Logical>, rows: usize) -> Rect {
    let height = MENU_ROW * (rows.clamp(1, MENU_ROWS) as i32 + 2) + 32;
    rect(8, screen.h - BAR - 8 - height, MENU_WIDTH, height)
}

/// A row of the launcher, from its corner. The typed text comes first, then the apps.
pub fn menu_row(number: usize) -> Rect {
    rect(8, 8 + MENU_ROW * number as i32, MENU_WIDTH - 16, MENU_ROW)
}

/// The place of a way to end in the launcher, from its corner. Both share the last row.
pub fn menu_end(rows: usize, end: End) -> Rect {
    let row = menu_row(rows.clamp(1, MENU_ROWS) + 1);
    let half = row.size.w / 2;
    rect(row.loc.x + if end == End::Restart { half } else { 0 }, row.loc.y + 16, half, MENU_ROW)
}

/// What is at this place of the launcher.
pub fn menu_part(screen: Size<i32, Logical>, rows: usize, point: Point<f64, Logical>) -> Option<Choice> {
    let inside = point.to_i32_floor() - menu(screen, rows).loc;
    let app = (0..rows.min(MENU_ROWS)).find(|number| menu_row(number + 1).contains(inside)).map(Choice::App);
    app.or_else(|| [End::TurnOff, End::Restart].into_iter().find(|end| menu_end(rows, *end).contains(inside)).map(Choice::End))
}

/// The title bar above a window with this place.
pub fn title(contents: Rect) -> Rect {
    rect(contents.loc.x, contents.loc.y - TITLE, contents.size.w, TITLE)
}

/// What of a window is at this point. `framed` says whether the window has a title bar from us, and
/// `fixed` whether its edges stay where they are.
pub fn part(contents: Rect, framed: bool, fixed: bool, point: Point<f64, Logical>) -> Option<Part> {
    let point = point.to_i32_floor();
    let whole = if framed { contents.merge(title(contents)) } else { contents };
    if contents.contains(point) {
        return Some(Part::Contents);
    }
    if whole.contains(point) {
        let button = (contents.loc.x + contents.size.w - 1 - point.x) / BUTTON;
        return Some(match button {
            0 => Part::Close,
            1 => Part::Maximize,
            2 => Part::Minimize,
            _ => Part::Title,
        });
    }
    // A window that draws its own frame also has its own edges.
    let outside = rect(whole.loc.x - GRIP, whole.loc.y - GRIP, whole.size.w + 2 * GRIP, whole.size.h + 2 * GRIP);
    if fixed || !framed || !outside.contains(point) {
        return None;
    }
    let end = whole.loc + whole.size;
    // A corner takes both sides, and reaches a bit along them.
    let near = 2 * GRIP;
    let (across, down) = (point.x < whole.loc.x || point.x >= end.x, point.y < whole.loc.y || point.y >= end.y);
    Some(Part::Edge(Edges {
        left: point.x < whole.loc.x + if down { near } else { 0 },
        right: point.x >= end.x - if down { near } else { 0 },
        top: point.y < whole.loc.y + if across { near } else { 0 },
        bottom: point.y >= end.y - if across { near } else { 0 },
    }))
}

/// Where a new window goes: in the middle, and each a bit further than the one before.
pub fn new_place(size: Size<i32, Logical>, area: Rect, framed: bool, others: usize) -> Rect {
    let title = if framed { TITLE } else { 0 };
    let step = TITLE * (others % 8) as i32;
    let start = |room: i32, size: i32, first: i32| {
        let last = room - size;
        ((first + last) / 2 + step).min(last).max(first)
    };
    rect(area.loc.x + start(area.size.w, size.w, 0), area.loc.y + start(area.size.h, size.h, title), size.w, size.h)
}

/// The contents of a maximized window.
pub fn maximized(area: Rect, framed: bool) -> Rect {
    let title = if framed { TITLE } else { 0 };
    rect(area.loc.x, area.loc.y + title, area.size.w, area.size.h - title)
}

/// A window whose title bar was pulled keeps enough on the screen to be pulled back.
pub fn keep_reachable(place: Rect, area: Rect) -> Rect {
    let x = place.loc.x.clamp(area.loc.x + 2 * BUTTON - place.size.w, area.loc.x + area.size.w - 2 * BUTTON);
    let y = place.loc.y.clamp(area.loc.y + TITLE, area.loc.y + area.size.h);
    rect(x, y, place.size.w, place.size.h)
}

/// The new size after the mouse has pulled these edges so far. Zero as largest size means no limit.
pub fn resized(size: Size<i32, Logical>, edges: Edges, by: Point<i32, Logical>, least: Size<i32, Logical>, most: Size<i32, Logical>) -> Size<i32, Logical> {
    let new = |size: i32, by: i32, start: bool, end: bool, least: i32, most: i32| {
        let size = size + if start { -by } else if end { by } else { 0 };
        let least = least.max(4 * BUTTON);
        size.clamp(least, if most > 0 { most.max(least) } else { i32::MAX })
    };
    (new(size.w, by.x, edges.left, edges.right, least.w, most.w), new(size.h, by.y, edges.top, edges.bottom, least.h, most.h)).into()
}

/// The place for contents of this size when the edges other than `edges` stay where they were.
pub fn anchored(old: Rect, size: Size<i32, Logical>, edges: Edges) -> Rect {
    let x = if edges.left { old.loc.x + old.size.w - size.w } else { old.loc.x };
    let y = if edges.top { old.loc.y + old.size.h - size.h } else { old.loc.y };
    rect(x, y, size.w, size.h)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: (i32, i32) = (1920, 1080);

    #[test]
    fn a_window_has_buttons_edges_and_corners() {
        let place = rect(100, 100, 800, 600);
        let at = |x: f64, y: f64| part(place, true, false, (x, y).into());
        assert_eq!(at(100.0, 100.0), Some(Part::Contents));
        assert_eq!(at(899.9, 99.9), Some(Part::Close));
        assert_eq!(at(851.0, 70.0), Some(Part::Maximize));
        assert_eq!(at(800.0, 70.0), Some(Part::Minimize));
        assert_eq!(at(700.0, 70.0), Some(Part::Title));
        assert_eq!(at(95.0, 400.0), Some(Part::Edge(Edges { left: true, ..Edges::default() })));
        assert_eq!(at(905.0, 705.0), Some(Part::Edge(Edges { right: true, bottom: true, ..Edges::default() })));
        assert_eq!(at(110.0, 65.0), Some(Part::Edge(Edges { left: true, top: true, ..Edges::default() })));
        assert_eq!(at(910.0, 400.0), None);
        assert_eq!(part(place, true, true, (95.0, 400.0).into()), None);
        assert_eq!(part(place, false, false, (200.0, 90.0).into()), None);
    }

    #[test]
    fn the_taskbar_and_the_launcher_know_their_apps() {
        let screen = SCREEN.into();
        assert_eq!(bar_part(screen, 2, (47.0, 1040.0).into()), Some(BarPart::Launcher));
        assert_eq!(bar_part(screen, 2, (100.0, 1079.0).into()), Some(BarPart::App(1)));
        assert_eq!(bar_part(screen, 2, (144.0, 1079.0).into()), Some(BarPart::Nothing));
        assert_eq!(bar_part(screen, 2, (47.0, 1031.0).into()), None);
        let place = menu(screen, 3);
        let row = place.loc + menu_row(2).loc;
        assert_eq!(menu_part(screen, 3, row.to_f64()), Some(Choice::App(1)));
        assert_eq!(menu_part(screen, 1, row.to_f64()), None);
        for (rows, end) in [(0, End::TurnOff), (3, End::Restart), (50, End::Restart)] {
            let (place, whole) = (menu_end(rows, end), menu(screen, rows));
            assert_eq!(menu_part(screen, rows, (whole.loc + place.loc).to_f64()), Some(Choice::End(end)));
            assert_eq!(place.loc.y + place.size.h + 8, whole.size.h);
        }
    }

    #[test]
    fn windows_start_on_the_screen() {
        let area = work_area(SCREEN.into());
        assert_eq!(new_place((800, 600).into(), area, true, 0), rect(560, 232, 800, 600));
        for others in 0..20 {
            let place = new_place((1900, 900).into(), area, true, others);
            assert!(area.contains_rect(place.merge(title(place))), "{place:?}");
        }
        assert_eq!(new_place((3000, 2000).into(), area, true, 3).loc, (0, TITLE).into());
        assert_eq!(maximized(area, true), rect(0, 32, 1920, 1000));
    }

    #[test]
    fn pulling_an_edge_leaves_the_other_side_alone() {
        let old = rect(100, 100, 800, 600);
        let edges = Edges { left: true, bottom: true, ..Edges::default() };
        let size = resized(old.size, edges, (50, 20).into(), (0, 0).into(), (0, 0).into());
        assert_eq!(anchored(old, size, edges), rect(150, 100, 750, 620));
        let least = resized(old.size, edges, (5000, 20).into(), (300, 0).into(), (0, 610).into());
        assert_eq!(anchored(old, least, edges), rect(600, 100, 300, 610));
    }

    #[test]
    fn a_window_cannot_be_lost() {
        let area = work_area(SCREEN.into());
        let place = keep_reachable(rect(-5000, -300, 800, 600), area);
        assert!(area.overlaps(title(place)) && place.loc.y == TITLE);
        assert_eq!(keep_reachable(rect(5000, 5000, 800, 600), area).loc, (1824, 1032).into());
    }
}
