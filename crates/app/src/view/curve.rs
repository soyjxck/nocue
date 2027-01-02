// SPDX-License-Identifier: GPL-3.0-or-later
//! GPUI draws the curve and reports logical plot coordinates. The cooling page owns
//! hit testing, snapping, constraints, undo and the decision to offer a copy.

use gpui::{
    AccessibleAction, App, Bounds, ContentMask, CursorStyle, Entity, FocusHandle, FontWeight, Hitbox, HitboxBehavior, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent, PathBuilder, Pixels, Point, Rgba, Role, ShapedLine,
    Subscription, TextAlign, Window, canvas, div, fill, linear_color_stop, linear_gradient, point, prelude::*, px, relative, size,
};

use super::super::kit::{Node, custom};
use super::Colors;
use crate::{CurveData, CurveKey, MainWindow, QuestionData, ShellData, Spot, System};

const MENU_WIDTH: f32 = 186.0;
const MENU_HEIGHT: f32 = 38.0;
const LEFT: f32 = 48.0;
const TOP: f32 = 10.0;
const RIGHT: f32 = 13.0;
const BOTTOM: f32 = 36.0;

pub(super) fn graph(w: &MainWindow, enabled: bool, height: f32) -> Node {
    let d = w.global::<CurveData>();
    let shell = w.global::<ShellData>();
    let question = w.global::<QuestionData>();
    let colors = Colors::new(&w.global::<System>(), enabled);
    custom(move |window, cx| {
        let state = window
            .use_keyed_state("speed-curve-input", cx, |window, cx| Input::new(d.clone(), shell.clone(), question.clone(), window, cx));
        if state.read(cx).menu.is_some() && (!enabled || !d.get_can_remove() || d.get_read_only()) {
            state.update(cx, |s, _| s.menu = None);
        }
        let focus = state.read(cx).focus.clone();
        if !enabled && focus.is_focused(window) {
            // Disabled keyed inputs stay alive even though they leave the focus tree.
            window.blur(cx);
        }
        let menu = state.read(cx).menu;
        let focused = enabled && focus.is_focused(window) && window.last_input_was_keyboard();
        let keys = state.clone();
        let menu_state = state.clone();
        let data = d.clone();
        let chart = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hit, window, cx| {
                let Some(plot) = Plot::new(bounds) else { return };
                window.with_content_mask(Some(ContentMask { bounds: bounds.dilate(px(5.)) }), |window| {
                    plot.paint(&data, colors, focused, window, cx);
                });
                if enabled {
                    let cursor = if data.get_hot() >= 0 {
                        CursorStyle::PointingHand
                    } else if data.get_has_ghost() && !data.get_read_only() {
                        CursorStyle::Crosshair
                    } else {
                        CursorStyle::Arrow
                    };
                    window.set_cursor_style(cursor, &hit);
                    listen(state, hit, plot, window);
                }
            },
        )
        .size_full();

        let description = if d.get_read_only() {
            "Built-in curve. Make a copy to edit it."
        } else {
            "Page Up and Page Down select a point. Arrows move it. Shift increases the step. Insert adds a point and Delete removes it."
        };
        let mut graph = div()
            .id("speed-curve")
            .relative()
            .w_full()
            .h(px(height))
            .flex_none()
            .role(Role::ListBox)
            .aria_label("Speed curve")
            .aria_description(description)
            .aria_disabled(!enabled)
            .when(enabled, |el| {
                el.track_focus(&focus).on_key_down(move |e, window, cx| {
                    keys.update(cx, |s, cx| s.key(e, window, cx));
                })
            })
            .child(chart)
            .child(point_targets(&d, enabled));
        if let Some(at) = menu {
            graph = graph.child(remove_menu(at, menu_state, colors));
        }
        graph.into_any_element()
    })
}

/// Expose each drawn point as a selectable item without adding a second set
/// of tab stops. Ordinary pointer input still uses the editor's nearest point.
fn point_targets(d: &CurveData, enabled: bool) -> gpui::Div {
    let points = d.get_points();
    let mut targets = div().absolute().left(px(LEFT)).top(px(TOP)).right(px(RIGHT)).bottom(px(BOTTOM));
    for (i, p) in points.iter().enumerate() {
        let Ok(index) = i32::try_from(i) else { break };
        let selected = index == d.get_selected();
        let choose = d.clone();
        targets = targets.child(
            div()
                .id(("speed-point", i))
                .absolute()
                .left(relative(p.x))
                .top(relative(1.0 - p.y))
                .ml(px(-14.))
                .mt(px(-14.))
                .size(px(28.))
                .role(Role::ListBoxOption)
                .aria_label(p.spoken)
                .aria_position_in_set(i + 1)
                .aria_size_of_set(points.row_count())
                .aria_selected(selected)
                .aria_disabled(!enabled)
                .when(selected, |el| el.aria_active_descendant())
                .when(enabled, |el| el.on_a11y_action(AccessibleAction::Click, move |_, _, _| choose.invoke_select(index))),
        );
    }
    targets
}

struct Input {
    curve: CurveData,
    shell: ShellData,
    question: QuestionData,
    focus: FocusHandle,
    _watch: [Subscription; 2],
    pressed: bool,
    hovered: bool,
    keyboard: bool,
    menu: Option<Point<Pixels>>,
}

impl Input {
    fn new(curve: CurveData, shell: ShellData, question: QuestionData, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        let entered = cx.on_focus(&focus, window, |s, window, _| {
            if s.enabled() && window.last_input_was_keyboard() {
                s.keyboard(true);
            }
        });
        let left = cx.on_blur(&focus, window, |s, _, cx| {
            s.release();
            s.leave();
            s.keyboard(false);
            if s.menu.take().is_some() {
                cx.notify();
            }
        });
        Self { curve, shell, question, focus, _watch: [entered, left], pressed: false, hovered: false, keyboard: false, menu: None }
    }

    fn enabled(&self) -> bool {
        self.shell.get_can_change() && !self.question.get_open()
    }

    fn keyboard(&mut self, on: bool) {
        if self.keyboard != on {
            self.keyboard = on;
            self.curve.invoke_focus(on);
        }
    }

    fn release(&mut self) {
        if std::mem::take(&mut self.pressed) {
            self.curve.invoke_release();
        }
    }

    fn leave(&mut self) {
        if std::mem::take(&mut self.hovered) {
            self.curve.invoke_leave();
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let stroke = &event.keystroke;
        let modifiers = stroke.modifiers;
        if !self.enabled() || modifiers.control || modifiers.alt || modifiers.platform {
            return;
        }
        if self.menu.is_some() {
            match stroke.key.as_str() {
                "enter" | "space" | "delete" | "backspace" => self.remove(cx),
                "escape" => {
                    self.menu = None;
                    cx.notify();
                }
                _ => return,
            }
        } else {
            let big = modifiers.shift;
            let (key, step) = match stroke.key.as_str() {
                "left" => (CurveKey::Left, big),
                "right" => (CurveKey::Right, big),
                "up" => (CurveKey::Up, big),
                "down" => (CurveKey::Down, big),
                "pagedown" | "+" => (CurveKey::Next, false),
                "pageup" | "-" => (CurveKey::Previous, false),
                "home" => (CurveKey::First, false),
                "end" => (CurveKey::Last, false),
                "insert" | "enter" => (CurveKey::Add, false),
                "delete" | "backspace" => (CurveKey::Remove, false),
                _ if stroke.key_char.as_deref() == Some("+") => (CurveKey::Next, false),
                _ => return,
            };
            self.release();
            self.leave();
            self.keyboard(true);
            self.curve.invoke_key(key, step);
        }
        window.prevent_default();
        cx.stop_propagation();
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        if self.menu.take().is_some() && self.enabled() && self.curve.get_can_remove() && !self.curve.get_read_only() {
            self.curve.invoke_remove();
        }
        cx.notify();
    }
}

fn remove_menu(at: Point<Pixels>, state: Entity<Input>, colors: Colors) -> gpui::AnyElement {
    let close = state.clone();
    div()
        .id("curve-remove")
        .absolute()
        .left(at.x)
        .top(at.y)
        .w(px(MENU_WIDTH))
        .h(px(MENU_HEIGHT))
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(12.))
        .border_1()
        .border_color(colors.soft)
        .text_size(px(14.))
        .text_color(colors.ink)
        .bg(colors.panel)
        .shadow_md()
        .cursor_pointer()
        .hover(move |style| style.bg(colors.ink).text_color(colors.panel))
        .role(Role::Button)
        .aria_label("Remove this point")
        .aria_keyshortcuts("Delete")
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_mouse_down_out(move |_, _, cx| {
            close.update(cx, |s, cx| {
                s.menu = None;
                cx.notify();
            });
            // A click dismissing the menu must not add a point underneath.
            cx.stop_propagation();
        })
        .on_click(move |_, _, cx| state.update(cx, |s, cx| s.remove(cx)))
        .child("Remove this point")
        .into_any_element()
}

fn listen(state: Entity<Input>, hit: Hitbox, plot: Plot, window: &mut Window) {
    let down = state.clone();
    let target = hit.clone();
    window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
        if !phase.bubble() || !target.is_hovered(window) || !matches!(e.button, MouseButton::Left | MouseButton::Right) {
            return;
        }
        down.update(cx, |s, cx| {
            if !s.enabled() || s.menu.is_some() {
                return;
            }
            s.focus.focus(window, cx);
            s.keyboard(false);
            s.release();
            s.hovered = true;
            let spot = plot.spot(e.position);
            if e.button == MouseButton::Left {
                s.pressed = true;
                s.curve.invoke_press(spot);
            } else if s.curve.invoke_right_press(spot) {
                let offset = e.position - target.origin;
                let x = offset.x.min(target.size.width - px(MENU_WIDTH)).max(px(0.));
                let y = offset.y.min(target.size.height - px(MENU_HEIGHT)).max(px(0.));
                s.menu = Some(point(x, y));
                cx.notify();
            }
            cx.stop_propagation();
        });
    });
    // A move or release outside the plot still belongs to the drag that began here.
    let moving = state.clone();
    let bounds = hit.clone();
    window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
        if !phase.capture() {
            return;
        }
        let inside = bounds.is_hovered(window);
        let input = moving.read(cx);
        if !inside && !input.pressed && !input.hovered {
            return;
        }
        moving.update(cx, |s, _| {
            if !s.enabled() || s.menu.is_some() {
                s.release();
                s.leave();
                return;
            }
            if !e.dragging() {
                s.release();
            }
            if !s.pressed && (!inside || e.pressed_button.is_some()) {
                s.leave();
                return;
            }
            s.hovered = true;
            s.keyboard(false);
            s.curve.invoke_move(plot.spot(e.position), s.pressed);
        });
    });
    let exit = state.clone();
    window.on_mouse_event(move |e: &MouseExitEvent, phase, _, cx| {
        if phase.capture() && e.pressed_button != Some(MouseButton::Left) && exit.read(cx).hovered {
            exit.update(cx, |s, _| {
                s.release();
                s.leave();
            });
        }
    });
    window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
        if phase.capture() && e.button == MouseButton::Left && state.read(cx).pressed {
            state.update(cx, |s, _| {
                s.release();
                if !hit.is_hovered(window) {
                    s.leave();
                }
            });
        }
    });
}

#[derive(Clone, Copy)]
struct Plot {
    left: f32,
    top: f32,
    width: f32,
    height: f32,
}

impl Plot {
    fn new(bounds: Bounds<Pixels>) -> Option<Self> {
        let width = f32::from(bounds.size.width) - LEFT - RIGHT;
        let height = f32::from(bounds.size.height) - TOP - BOTTOM;
        (width > 0.0 && height > 0.0).then(|| Self {
            left: f32::from(bounds.left()) + LEFT,
            top: f32::from(bounds.top()) + TOP,
            width,
            height,
        })
    }

    fn x(self, fraction: f32) -> f32 {
        self.left + self.width * fraction
    }

    fn y(self, fraction: f32) -> f32 {
        self.top + self.height * (1.0 - fraction)
    }

    fn spot(self, at: Point<Pixels>) -> Spot {
        Spot { x: f32::from(at.x) - self.left, y: f32::from(at.y) - self.top, width: self.width, height: self.height }
    }
}

fn at(x: f32, y: f32) -> Point<Pixels> {
    point(px(x), px(y))
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
    Bounds::new(at(x, y), size(px(width), px(height)))
}

fn dot(window: &mut Window, center: Point<Pixels>, radius: f32, face: Rgba, border: Rgba, thickness: f32) {
    let bounds = Bounds::new(center - at(radius, radius), size(px(radius * 2.0), px(radius * 2.0)));
    window.paint_quad(fill(bounds, face).corner_radii(px(radius)).border_widths(px(thickness)).border_color(border));
}

fn words(window: &Window, text: String, ink: Rgba, strong: bool) -> ShapedLine {
    let text = text.replace(['\r', '\n'], " ");
    let mut run = window.text_style().to_run(text.len());
    run.color = ink.into();
    run.font.weight = if strong { FontWeight::SEMIBOLD } else { FontWeight::NORMAL };
    window.text_system().shape_line(text.into(), px(12.5), &[run], None)
}

fn write(line: &ShapedLine, x: f32, center_y: f32, window: &mut Window, cx: &mut App) {
    let _ = line.paint(at(x, center_y - 9.0), px(18.0), TextAlign::Left, None, window, cx);
}

fn flag(line: &ShapedLine, x: f32, y: f32, face: Rgba, edge: Rgba, window: &mut Window, cx: &mut App) {
    let bounds = rect(x, y, f32::from(line.width()) + 16.0, 24.0);
    window.paint_quad(fill(bounds, face).corner_radii(px(12.0)).border_widths(px(1.0)).border_color(edge));
    write(line, x + 8.0, y + 12.0, window, cx);
}

impl Plot {
    // The page supplies only absolute line segments on a 1000 × 1000 field, including
    // the flat sections before the first and after the last point.
    fn path(self, mut path: PathBuilder, commands: &str) -> Option<gpui::Path> {
        let mut tokens = commands.split_ascii_whitespace();
        let coordinate = |s: &str| s.parse::<f32>().ok().filter(|x| x.is_finite()).map(|x| x / 1000.0);
        while let Some(command) = tokens.next() {
            if command == "Z" {
                path.close();
                continue;
            }
            let (op, x) = command.split_at_checked(1)?;
            let p = at(self.x(coordinate(x)?), self.top + self.height * coordinate(tokens.next()?)?);
            match op {
                "M" => path.move_to(p),
                "L" => path.line_to(p),
                _ => return None,
            }
        }
        path.build().ok()
    }

    fn paint(self, d: &CurveData, c: Colors, focused: bool, window: &mut Window, cx: &mut App) {
        self.axes(d, c, window, cx);
        let limit = d.get_limit().clamp(0.0, 1.0);
        let end = self.x(limit);
        let floor = d.get_least().clamp(0.0, 1.0);
        if floor > 0.0 {
            let band = rect(self.left, self.y(floor), self.width, self.height * floor);
            if !c.contrast {
                window.paint_quad(fill(band, c.soft.opacity(0.07)));
            }
            window.paint_quad(fill(rect(self.left, self.y(floor), self.width, 1.0), c.soft));
        }
        if limit < 1.0 {
            let width = self.x(1.0) - end;
            if !c.contrast {
                let radii = gpui::Corners { top_right: px(12.), ..Default::default() };
                window.paint_quad(fill(rect(end, self.top, width, self.height), c.danger.opacity(0.11)).corner_radii(radii));
            }
            window.paint_quad(fill(rect(end - 0.75, self.top, 1.5, self.height), c.danger));
            let text = words(window, d.get_limit_text(), c.danger, true);
            let length = f32::from(text.width());
            if length + 16.0 < width {
                write(&text, end + 13.0, self.top + 19.0, window, cx);
            } else {
                write(&text, end - length - 8.0, self.y(0.0) - 14.0, window, cx);
            }
        }
        // Beyond the coolant limit the profile no longer controls the speed.
        let mask = ContentMask { bounds: rect(self.left, self.top - 2.0, self.width * limit, self.height + 4.0) };
        if limit > 0.0 {
            window.with_content_mask(Some(mask), |window| self.lines(d, c, window, cx));
        }
        self.markers(d, c, focused, window);
        if floor > 0.0 {
            let text = words(window, d.get_least_text(), c.soft, false);
            write(&text, self.left + 10.0, self.y(0.0) - 16.0, window, cx);
        }
        self.labels(d, c, window, cx);
    }

    fn axes(self, d: &CurveData, c: Colors, window: &mut Window, cx: &mut App) {
        let chosen = d.get_chosen();
        let pixel = 1. / window.scale_factor();
        let align = |n: f32| (n / pixel).round() * pixel;
        let step = if self.height < 170. { 50 } else { 25 };
        for percent in (0..=100).step_by(step) {
            let y = self.y(percent as f32 / 100.0);
            window.paint_quad(fill(rect(self.left, align(y), self.width, pixel), c.rule));
            if !chosen.shown || (self.y(chosen.y) - y).abs() > 17.0 {
                let text = words(window, format!("{percent}%"), c.faint, false);
                write(&text, self.left - f32::from(text.width()) - 12.0, y, window, cx);
            }
        }
        for tick in d.invoke_ticks(self.width, d.get_axis_from(), d.get_axis_to()).iter() {
            let x = self.x(tick.at);
            let y = self.y(0.0);
            window.paint_quad(fill(rect(align(x), y, pixel, 7.0), c.other));
            if !chosen.shown || (self.x(chosen.x) - x).abs() > 40.0 {
                let text = words(window, tick.label, c.faint, false);
                let width = f32::from(text.width());
                write(&text, (x - width * 0.5).min(self.x(1.0) + 14.0 - width), y + 21.0, window, cx);
            }
        }
    }

    fn lines(self, d: &CurveData, c: Colors, window: &mut Window, cx: &mut App) {
        if !c.contrast
            && let Some(area) = self.path(PathBuilder::fill(), &d.get_area())
        {
            let top = linear_color_stop(c.ink.opacity(0.18), 0.0);
            let bottom = linear_color_stop(c.ink.opacity(0.01), 1.0);
            window.paint_path(area, linear_gradient(180.0, top, bottom));
        }
        let mut labels = Vec::new();
        for other in d.get_others().iter() {
            if let Some(line) = self.path(PathBuilder::stroke(px(1.5)), &other.line) {
                window.paint_path(line, c.other);
            }
            let mut y = self.y(other.y) - 12.0;
            if y < self.top + 9.0 {
                y += 24.0;
            }
            while labels.iter().any(|&placed: &f32| (placed - y).abs() < 18.0) {
                y += if other.y > 0.5 { 18.0 } else { -18.0 };
            }
            labels.push(y);
            let text = words(window, other.name, c.faint, false);
            write(&text, self.left + 9.0, y, window, cx);
        }
        if let Some(line) = self.path(PathBuilder::stroke(px(3.2)), &d.get_line()) {
            window.paint_path(line, c.ink);
        }
    }

    fn markers(self, d: &CurveData, c: Colors, focused: bool, window: &mut Window) {
        let chosen = d.get_chosen();
        if chosen.shown {
            let (x, y) = (self.x(chosen.x), self.y(chosen.y));
            let mut cross = PathBuilder::stroke(px(1.2)).dash_array(&[px(4.0), px(4.0)]);
            cross.move_to(at(self.left, y));
            cross.line_to(at(x, y));
            cross.line_to(at(x, self.y(0.0)));
            if let Ok(path) = cross.build() {
                window.paint_path(path, if c.contrast { c.ink } else { c.ink.opacity(0.55) });
            }
        }
        let now = d.get_now();
        if now.shown {
            window.paint_quad(fill(rect(self.x(now.x) - 1.0, self.y(now.y), 2.0, self.height * now.y), c.live));
        }
        let selected = usize::try_from(d.get_selected()).ok();
        let hot = usize::try_from(d.get_hot()).ok();
        for (i, p) in d.get_points().iter().enumerate() {
            let center = at(self.x(p.x), self.y(p.y));
            if selected == Some(i) && focused {
                dot(window, center, 15.0, c.panel, c.focus, 1.5);
            }
            if d.get_read_only() {
                dot(window, center, 5.0, c.panel, c.ink, 2.0);
            } else if selected == Some(i) {
                dot(window, center, 12.0, c.ink, c.panel, 3.5);
            } else {
                dot(window, center, if hot == Some(i) { 10.0 } else { 8.5 }, c.panel, c.ink, 3.0);
            }
        }
        if now.shown {
            dot(window, at(self.x(now.x), self.y(now.y)), 8.0, c.live, c.panel, 2.5);
        }
        if d.get_has_ghost() && !d.get_read_only() {
            let ghost = d.get_ghost();
            let (x, y) = (self.x(ghost.x), self.y(ghost.y));
            dot(window, at(x, y), 10.0, c.panel, c.ink, 1.5);
            window.paint_quad(fill(rect(x - 5.0, y - 0.8, 10.0, 1.6), c.ink));
            window.paint_quad(fill(rect(x - 0.8, y - 5.0, 1.6, 10.0), c.ink));
        }
    }

    fn labels(self, d: &CurveData, c: Colors, window: &mut Window, cx: &mut App) {
        let now = d.get_now();
        let chosen = d.get_chosen();
        // The point is already marked on both axes and in the editor. Keep the
        // plotting area clear for the live measurement and the other channels.
        if now.shown {
            let line = words(window, now.text, c.live, true);
            let width = f32::from(line.width()) + 16.;
            let spot = d.invoke_place(false, width, 0., 24., 0., self.width, self.height, d.get_revision());
            flag(&line, self.left + spot.x, self.top + spot.y, c.panel, c.panel, window, cx);
        }
        if chosen.shown {
            let (ink, face) = if chosen.strong { (c.panel, c.ink) } else { (c.ink, c.panel) };
            let speed = words(window, d.get_chosen_percent(), ink, true);
            let temp = words(window, d.get_chosen_degrees(), ink, true);
            let x = (self.left - 21.0 - f32::from(speed.width())).max(self.left - LEFT);
            flag(&speed, x, self.y(chosen.y) - 12.0, face, c.ink, window, cx);
            let width = f32::from(temp.width()) + 16.0;
            let x = (self.x(chosen.x) - width * 0.5).min(self.x(1.0) + RIGHT - width);
            flag(&temp, x, self.y(0.0) + 9.0, face, c.ink, window, cx);
        }
    }
}
