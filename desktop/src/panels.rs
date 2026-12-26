//! What the title bars, the taskbar and the launcher look like.

use fontdue::Font;
use smithay::utils::Point;

use crate::canvas::{ACCENT, BACKGROUND, Canvas, DANGER, FAINT, ICON, RAISED, SURFACE, TEXT};
use crate::layout::{self, BAR, BUTTON, Choice, End, MENU_ROWS, MENU_WIDTH, Part, Rect, TITLE};

/// Everything a title bar shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Title {
    pub width: i32,
    pub text: String,
    pub active: bool,
    pub maximized: bool,
    pub hover: Option<Button>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Minimize,
    Maximize,
    Close,
}

impl Button {
    pub fn of(part: Part) -> Option<Button> {
        match part {
            Part::Minimize => Some(Button::Minimize),
            Part::Maximize => Some(Button::Maximize),
            Part::Close => Some(Button::Close),
            _ => None,
        }
    }
}

fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
    Rect::new((x, y).into(), (width, height).into())
}

impl Title {
    pub fn draw(&self, font: &Font) -> Canvas {
        let mut canvas = Canvas::new(self.width, TITLE, if self.active { RAISED } else { SURFACE });
        let color = if self.active { TEXT } else { FAINT };
        for (number, button) in [Button::Close, Button::Maximize, Button::Minimize].into_iter().enumerate() {
            let left = self.width - BUTTON * (number as i32 + 1);
            let hover = self.hover == Some(button);
            if hover {
                canvas.fill(rect(left, 0, BUTTON, TITLE), if button == Button::Close { DANGER } else { SURFACE });
            }
            let color = if hover { TEXT } else { color };
            let sign = rect(left + (BUTTON - 10) / 2, (TITLE - 10) / 2, 10, 10);
            match button {
                Button::Close => canvas.cross(sign, color),
                Button::Minimize => canvas.fill(rect(sign.loc.x, sign.loc.y + 5, 10, 1), color),
                Button::Maximize if self.maximized => {
                    canvas.frame(rect(sign.loc.x, sign.loc.y + 2, 8, 8), 1, color);
                    canvas.fill(rect(sign.loc.x + 2, sign.loc.y, 8, 1), color);
                    canvas.fill(rect(sign.loc.x + 9, sign.loc.y, 1, 8), color);
                }
                Button::Maximize => canvas.frame(sign, 1, color),
            }
        }
        let room = self.width - 3 * BUTTON - 24;
        if room > 0 {
            canvas.text(font, rect(16, 0, room, TITLE), &self.text, color);
        }
        canvas
    }
}

/// An app on the taskbar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown {
    /// Its number in the list of pictures.
    pub picture: usize,
    pub open: bool,
    pub active: bool,
}

/// Everything the taskbar shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bar {
    pub width: i32,
    pub apps: Vec<Shown>,
    pub hover: Option<usize>,
    pub menu: bool,
    /// The time and the date.
    pub clock: [String; 2],
}

impl Bar {
    pub fn draw(&self, font: &Font, pictures: &[Canvas]) -> Canvas {
        let mut canvas = Canvas::new(self.width, BAR, SURFACE);
        if self.menu {
            canvas.fill(rect(0, 0, BAR, BAR), RAISED);
        }
        // The sign of Project Rust.
        canvas.frame(rect(14, 14, 20, 20), 4, ACCENT);
        canvas.fill(rect(22, 22, 4, 4), ACCENT);
        for (number, app) in self.apps.iter().enumerate() {
            let place = layout::bar_app(number);
            if app.active || self.hover == Some(number) {
                canvas.fill(place, RAISED);
            }
            if let Some(picture) = pictures.get(app.picture) {
                canvas.picture(picture, place.loc + Point::from(((BAR - ICON) / 2, (BAR - ICON) / 2 - 1)));
            }
            if app.open {
                let width = if app.active { 32 } else { 8 };
                canvas.fill(rect(place.loc.x + (BAR - width) / 2, BAR - 3, width, 3), if app.active { ACCENT } else { FAINT });
            }
        }
        let clock = layout::clock((self.width, BAR).into());
        for ((text, top), color) in self.clock.iter().zip([4, 22]).zip([TEXT, FAINT]) {
            let left = clock.loc.x + (clock.size.w - Canvas::text_width(font, text)) / 2;
            canvas.text(font, rect(left, top, clock.size.w, 22), text, color);
        }
        canvas
    }
}

/// Everything the open launcher shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Menu {
    pub typed: String,
    /// The number of its picture, and the name.
    pub apps: Vec<(usize, String)>,
    pub chosen: Option<Choice>,
    /// Whether windows still have to close before the computer turns off.
    pub waiting: bool,
}

impl Menu {
    pub fn draw(&self, font: &Font, pictures: &[Canvas]) -> Canvas {
        let rows = self.apps.len().clamp(1, MENU_ROWS);
        let mut canvas = Canvas::new(MENU_WIDTH, layout::menu((MENU_WIDTH, 0).into(), rows).size.h, SURFACE);
        canvas.frame(rect(0, 0, canvas.width, canvas.height), 1, RAISED);
        let field = layout::menu_row(0);
        let line = |row: Rect, left: i32| rect(row.loc.x + left, row.loc.y, row.size.w - left - 8, row.size.h);
        canvas.fill(rect(field.loc.x, field.loc.y + 2, field.size.w, field.size.h - 4), BACKGROUND);
        let (text, color) = if self.typed.is_empty() { ("Type to find an app", FAINT) } else { (self.typed.as_str(), TEXT) };
        canvas.text(font, line(field, 12), text, color);
        if self.apps.is_empty() {
            canvas.text(font, line(layout::menu_row(1), 12), "No app has this name", FAINT);
        }
        for (number, (picture, name)) in self.apps.iter().take(MENU_ROWS).enumerate() {
            let row = layout::menu_row(number + 1);
            if self.chosen == Some(Choice::App(number)) {
                canvas.fill(row, RAISED);
                canvas.fill(rect(row.loc.x, row.loc.y, 3, row.size.h), ACCENT);
            }
            if let Some(picture) = pictures.get(*picture) {
                canvas.picture(picture, row.loc + Point::from((8, 4)));
            }
            canvas.text(font, line(row, 52), name, TEXT);
        }
        for (end, text, sure) in [(End::TurnOff, "Turn off", "Turn off now"), (End::Restart, "Restart", "Restart now")] {
            let place = layout::menu_end(rows, end);
            if end == End::TurnOff {
                canvas.fill(rect(place.loc.x, place.loc.y - 8, MENU_WIDTH - 16, 1), RAISED);
            }
            if self.chosen == Some(Choice::End(end)) {
                canvas.fill(place, RAISED);
                canvas.fill(rect(place.loc.x, place.loc.y, 3, place.size.h), ACCENT);
            }
            canvas.text(font, line(place, 12), if self.waiting { sure } else { text }, TEXT);
        }
        canvas
    }
}

const ARROW: &str = "\
#
##
#.#
#..#
#...#
#....#
#.....#
#......#
#.......#
#........#
#.........#
#..........#
#......#####
#...#..#
#..# #..#
#.#  #..#
##    #..#
#     #..#
       ##
";
const BEAM: &str = "\
### ###
#..#..#
###.###
  #.#
  #.#
  #.#
  #.#
  #.#
  #.#
  #.#
  #.#
  #.#
  #.#
  #.#
###.###
#..#..#
### ###
";
const ACROSS: &str = "\
    ##       ##
   #.#       #.#
  #..#       #..#
 #...#########...#
#.................#
 #...#########...#
  #..#       #..#
   #.#       #.#
    ##       ##
";
const SLANTED: &str = "\
########
#.....#
#....#
#...#
#..#.#
#.# #.#
##   #.#   ##
#     #.# #.#
       #.#..#
        #...#
       #....#
      #.....#
     ########
";

/// The mouse pointers. Each has its picture and the place in it that points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pointer {
    Arrow,
    Beam,
    Across,
    Down,
    /// From the top left to the bottom right.
    Falling,
    Rising,
}

impl Pointer {
    pub fn draw(self) -> (Canvas, (i32, i32)) {
        let change = |lines: &str, flip: bool, turn: bool| {
            let old = Canvas::drawing(lines);
            let (width, height) = if turn { (old.height, old.width) } else { (old.width, old.height) };
            let pixels = (0..width * height).map(|number| {
                let (x, y) = (number % width, number / width);
                let (x, y) = if turn { (y, x) } else if flip { (width - 1 - x, y) } else { (x, y) };
                old.pixels[(y * old.width + x) as usize]
            }).collect();
            Canvas { width, height, pixels }
        };
        let picture = match self {
            Pointer::Arrow => return (Canvas::drawing(ARROW), (0, 0)),
            Pointer::Beam => Canvas::drawing(BEAM),
            Pointer::Across => Canvas::drawing(ACROSS),
            Pointer::Down => change(ACROSS, false, true),
            Pointer::Falling => Canvas::drawing(SLANTED),
            Pointer::Rising => change(SLANTED, true, false),
        };
        let middle = (picture.width / 2, picture.height / 2);
        (picture, middle)
    }
}
