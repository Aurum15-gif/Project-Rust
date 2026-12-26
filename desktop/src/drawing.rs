//! What is on the screen, from the front to the back, for any renderer.

use std::sync::Mutex;

use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement};
use smithay::backend::renderer::element::solid::{SolidColorBuffer, SolidColorRenderElement};
use smithay::backend::renderer::element::surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree};
use smithay::backend::renderer::element::{AsRenderElements, Kind};
use smithay::backend::renderer::{Color32F, ImportAll, ImportMem, Renderer};
use smithay::input::pointer::{CursorIcon, CursorImageStatus, CursorImageSurfaceData};
use smithay::render_elements;
use smithay::utils::{IsAlive, Logical, Physical, Point, Rectangle, Transform};
use smithay::wayland::compositor::with_states;

use crate::canvas::{self, Canvas, Color};
use crate::desktop::{Desktop, Extent};
use crate::layout::{self, Edges};
use crate::panels::{Bar, Menu, Pointer, Shown, Title};

render_elements! {
    pub Element<R> where R: ImportAll + ImportMem;
    Surface = WaylandSurfaceRenderElement<R>,
    Picture = MemoryRenderBufferRenderElement<R>,
    Color = SolidColorRenderElement,
}

/// A picture with what it shows. It is drawn again only when that changes.
struct Look<T> {
    shows: T,
    picture: MemoryRenderBuffer,
}

/// The pictures of the desktop's own parts.
#[derive(Default)]
pub struct Looks {
    titles: Vec<(u32, Look<Title>, SolidColorBuffer)>,
    bar: Option<Look<Bar>>,
    menu: Option<Look<Menu>>,
    pointer: Option<(Look<Pointer>, Point<i32, Logical>)>,
}

fn color(color: Color) -> Color32F {
    let part = |shift: u32| (color >> shift & 0xFF) as f32 / 255.0;
    Color32F::new(part(16), part(8), part(0), 1.0)
}

/// The color where nothing else is.
pub fn background() -> Color32F {
    color(canvas::BACKGROUND)
}

fn buffer(canvas: &Canvas, opaque: bool) -> MemoryRenderBuffer {
    let size = (canvas.width, canvas.height);
    let solid = opaque.then(|| vec![Rectangle::from_size(size.into())]);
    MemoryRenderBuffer::from_slice(&canvas.bytes(), Fourcc::Argb8888, size, 1, Transform::Normal, solid)
}

/// The picture for this, from before if it still shows the same.
fn look<T: PartialEq>(old: Option<Look<T>>, shows: T, draw: impl FnOnce(&T) -> MemoryRenderBuffer) -> Look<T> {
    match old {
        Some(look) if look.shows == shows => look,
        _ => Look { picture: draw(&shows), shows },
    }
}

fn pointer(icon: CursorIcon, edges: Option<Edges>) -> Pointer {
    if let Some(Edges { left, right, top, bottom }) = edges {
        return match (left || right, top || bottom) {
            (true, true) if left == top => Pointer::Falling,
            (true, true) => Pointer::Rising,
            (true, false) => Pointer::Across,
            _ => Pointer::Down,
        };
    }
    match icon {
        CursorIcon::Text | CursorIcon::VerticalText => Pointer::Beam,
        CursorIcon::EResize | CursorIcon::WResize | CursorIcon::EwResize | CursorIcon::ColResize => Pointer::Across,
        CursorIcon::NResize | CursorIcon::SResize | CursorIcon::NsResize | CursorIcon::RowResize => Pointer::Down,
        CursorIcon::NwResize | CursorIcon::SeResize | CursorIcon::NwseResize => Pointer::Falling,
        CursorIcon::NeResize | CursorIcon::SwResize | CursorIcon::NeswResize => Pointer::Rising,
        _ => Pointer::Arrow,
    }
}

impl Desktop {
    /// Everything on the screen, from the front to the back. Afterwards the screen counts as drawn.
    pub fn elements<R>(&mut self, renderer: &mut R) -> Result<Vec<Element<R>>, R::Error>
    where
        R: Renderer + ImportAll + ImportMem,
        R::TextureId: Clone + Send + 'static,
    {
        self.changed = false;
        let mut elements = Vec::new();
        let place = |point: Point<i32, Logical>| -> Point<i32, Physical> { point.to_physical(1) };
        let picture = |renderer: &mut R, buffer: &MemoryRenderBuffer, at: Point<i32, Logical>, kind: Kind| {
            MemoryRenderBufferRenderElement::from_buffer(renderer, place(at).to_f64(), buffer, None, None, None, kind).map(Element::Picture)
        };

        if matches!(&self.cursor, CursorImageStatus::Surface(surface) if !surface.alive()) {
            self.cursor = CursorImageStatus::default_named();
        }
        // The mouse is over a part of the desktop.
        let own = self.pointer.current_focus().is_none();
        match &self.cursor {
            CursorImageStatus::Hidden if !own => {}
            CursorImageStatus::Surface(surface) if !own => {
                let middle = with_states(surface, |states| {
                    states.data_map.get::<CursorImageSurfaceData>().map(|data: &Mutex<_>| data.lock().unwrap().hotspot).unwrap_or_default()
                });
                let at = place(self.mouse.to_i32_floor() - middle);
                elements.extend(render_elements_from_surface_tree(renderer, surface, at, 1.0, 1.0, Kind::Cursor).into_iter().map(Element::Surface));
            }
            status => {
                let icon = match status {
                    CursorImageStatus::Named(icon) if !own => *icon,
                    _ => CursorIcon::Default,
                };
                let wanted = pointer(icon, self.hover.edges.filter(|_| own));
                let shown = match self.looks.pointer.take() {
                    Some(shown) if shown.0.shows == wanted => shown,
                    _ => {
                        let (drawing, middle) = wanted.draw();
                        (Look { shows: wanted, picture: buffer(&drawing, false) }, middle.into())
                    }
                };
                elements.push(picture(renderer, &shown.0.picture, self.mouse.to_i32_floor() - shown.1, Kind::Cursor)?);
                self.looks.pointer = Some(shown);
            }
        }

        if let Some(launcher) = &self.launcher {
            let found = self.found_apps();
            let menu = Menu {
                typed: launcher.typed.clone(), chosen: Some(launcher.chosen), waiting: self.wished().is_some(),
                apps: found.iter().take(layout::MENU_ROWS).map(|app| (*app, self.apps[*app].name.clone())).collect(),
            };
            let menu = look(self.looks.menu.take(), menu, |menu| buffer(&menu.draw(&self.font, &self.pictures), true));
            elements.push(picture(renderer, &menu.picture, layout::menu(self.screen, found.len()).loc, Kind::Unspecified)?);
            self.looks.menu = Some(menu);
        }
        let front = self.front().map(|window| (window.number, window.extent));
        if self.launcher.is_some() || front.is_none_or(|(_, extent)| extent != Extent::Fullscreen) {
            let apps = self.bar_apps();
            // A window of an unknown app has the first letter of its name, drawn as a picture of its own.
            let mut pictures = self.pictures.clone();
            let apps = apps.into_iter().take(layout::bar_room(self.screen)).map(|(app, windows)| {
                let known = app < self.pictures.len();
                if !known && let Some(window) = self.windows.iter().find(|window| windows.contains(&window.number)) {
                    let name = if window.app.is_empty() { &window.title } else { window.app.rsplit('.').next().unwrap_or_default() };
                    pictures.push(Canvas::letter_icon(&self.font, name));
                }
                Shown {
                    picture: if known { app } else { pictures.len() - 1 },
                    open: !windows.is_empty(), active: front.is_some_and(|(front, _)| windows.contains(&front)),
                }
            }).collect();
            let bar = Bar { width: self.screen.w, apps, hover: self.hover.bar, menu: self.launcher.is_some(), clock: self.clock.clone() };
            let bar = look(self.looks.bar.take(), bar, |bar| buffer(&bar.draw(&self.font, &pictures), true));
            elements.push(picture(renderer, &bar.picture, layout::bar(self.screen).loc, Kind::Unspecified)?);
            self.looks.bar = Some(bar);
        }

        for floating in self.floating.iter().rev() {
            let Some(surface) = &floating.surface else { continue };
            let at = place(floating.window.geometry().loc);
            elements.extend(render_elements_from_surface_tree(renderer, surface, at, 1.0, 1.0, Kind::Unspecified).into_iter().map(Element::Surface));
        }
        let mut titles = std::mem::take(&mut self.looks.titles);
        for window in self.windows.iter().rev().filter(|window| window.visible()) {
            let contents: Vec<WaylandSurfaceRenderElement<R>> = match &window.x_surface {
                Some(surface) => render_elements_from_surface_tree(renderer, surface, place(window.origin()), 1.0, 1.0, Kind::Unspecified),
                None => window.window.render_elements(renderer, place(window.origin()), 1.0.into(), 1.0),
            };
            elements.extend(contents.into_iter().map(Element::Surface));
            if !window.has_title() {
                continue;
            }
            let title = Title {
                width: window.place.size.w, text: window.title.clone(), active: front.is_some_and(|(front, _)| front == window.number),
                maximized: window.extent == Extent::Maximized,
                hover: self.hover.button.filter(|(number, _)| *number == window.number).map(|(_, button)| button),
            };
            let old = titles.iter().position(|(number, ..)| *number == window.number).map(|place| titles.swap_remove(place));
            let (old, mut line) = old.map(|(_, look, line)| (Some(look), line)).unwrap_or_default();
            let title = look(old, title, |title| buffer(&title.draw(&self.font), true));
            let bar = layout::title(window.place);
            elements.push(picture(renderer, &title.picture, bar.loc, Kind::Unspecified)?);
            // A line of one pixel around the window.
            let whole = window.place.merge(bar);
            line.update(whole.size + (2, 2).into(), color(canvas::RAISED));
            let corner = place(whole.loc - Point::from((1, 1)));
            elements.push(Element::Color(SolidColorRenderElement::from_buffer(&line, corner, 1.0, 1.0, Kind::Unspecified)));
            self.looks.titles.push((window.number, title, line));
        }
        Ok(elements)
    }
}
