// SPDX-License-Identifier: GPL-3.0-or-later
//! Window chrome, navigation and the currently active GPUI page.
mod cooling;
mod devices;
mod dialogs;
mod frame;
mod glass;
mod home;
mod kit;
mod lighting;
mod scenes;
mod screen;
mod scroll;
mod sensors;
mod settings;
mod symbols;
use symbols::symbol_for;

use crate::*;
use gpui::{Context, ExternalPaths, FocusHandle, FontWeight, KeyDownEvent, ObjectFit, Rgba, Role, Window, div, img, prelude::*, px, rgb};
use std::borrow::Cow;

const PAGES: [(Page, &str); 8] = [
    (Page::Home, "Home"),
    (Page::Cooling, "Cooling"),
    (Page::Lighting, "Lighting"),
    (Page::Screen, "Screen"),
    (Page::Scenes, "Scenes"),
    (Page::Devices, "Devices"),
    (Page::Sensors, "Sensors"),
    (Page::Settings, "Settings"),
];
pub struct Root {
    main: MainWindow,
    tabs: [FocusHandle; 8],
    question: FocusHandle,
    previous: Option<FocusHandle>,
    asking: Option<u32>,
    entry: Option<FocusHandle>,
    scroll: gpui::ScrollHandle,
    grab: std::rc::Rc<std::cell::Cell<Option<f32>>>,
    dialog_scroll: gpui::ScrollHandle,
    page: Page,
    dragging: bool,
}
impl Root {
    pub fn new(main: MainWindow, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let _ = cx.text_system().add_fonts(vec![Cow::Borrowed(include_bytes!("../../ui/fonts/HostGrotesk.ttf"))]);
        let page = main.global::<ShellData>().get_page();
        let tabs = std::array::from_fn(|_| cx.focus_handle());
        tabs[page as usize].focus(window, cx);
        Self {
            main,
            tabs,
            question: cx.focus_handle(),
            previous: None,
            asking: None,
            page,
            dragging: false,
            entry: None,
            scroll: gpui::ScrollHandle::new(),
            grab: Default::default(),
            dialog_scroll: gpui::ScrollHandle::new(),
        }
    }
    fn navigate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.main.global::<QuestionData>().get_open() {
            return;
        }
        self.main.commit_number();
        self.tabs[index].focus(window, cx);
        self.main.global::<ShellData>().invoke_open(PAGES[index].0);
        cx.notify();
    }
    fn key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let m = k.modifiers;
        let key = k.key.as_str();
        let q = self.main.global::<QuestionData>();
        if key == "tab" {
            if m.shift { window.focus_prev(cx) } else { window.focus_next(cx) }
        } else if matches!(key, "pageup" | "pagedown") && !m.control && !m.alt && !m.shift {
            let scroll = if q.get_open() { &self.dialog_scroll } else { &self.scroll };
            let mut offset = scroll.offset();
            let step = scroll.bounds().size.height * 0.9;
            offset.y = (offset.y + if key == "pageup" { step } else { -step }).clamp(-scroll.max_offset().y, px(0.));
            scroll.set_offset(offset);
        } else if q.get_open() {
            match key {
                "escape" => q.invoke_refused(),
                "enter"
                    if q.get_can_accept()
                        && (self.question.is_focused(window) || self.entry.as_ref().is_some_and(|f| f.is_focused(window))) =>
                {
                    q.invoke_accepted()
                }
                _ => return,
            }
        } else if m.control && !m.alt && !m.shift {
            match key {
                "z" => self.main.global::<ShellData>().invoke_undo(),
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" => self.navigate(usize::from(key.as_bytes()[0] - b'1'), window, cx),
                _ => return,
            }
        } else if key == "escape" {
            let d = self.main.global::<DevicesData>();
            let scenes = self.main.global::<SceneData>();
            match self.page {
                Page::Devices if d.get_is_open() || d.get_grouping() || d.get_pairing() => d.invoke_back(),
                Page::Scenes if scenes.get_is_open() => scenes.invoke_back(),
                _ => return,
            }
            self.tabs[self.page as usize].focus(window, cx);
        } else if let Some(i) = self.tabs.iter().position(|tab| tab.is_focused(window)) {
            let n = PAGES.len();
            self.navigate(
                match key {
                    "up" | "left" => (i + n - 1) % n,
                    "down" | "right" => (i + 1) % n,
                    "home" => 0,
                    "end" => n - 1,
                    _ => return,
                },
                window,
                cx,
            )
        } else {
            return;
        }
        cx.stop_propagation();
        cx.notify();
    }
    fn sidebar(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let main = &self.main;
        let shell = main.global::<ShellData>();
        let system = main.global::<System>();
        let density = main.global::<Density>();
        let (compact, wide) = (density.get_compact(), density.get_wide());
        let contrast = system.get_contrast();
        let p = home::Palette::new(main);
        let pick = |c: Color, d, l| {
            if contrast {
                ink(c)
            } else if system.get_dark() {
                rgb(d)
            } else {
                rgb(l)
            }
        };
        let here = pick(system.get_highlight(), 0x24272c, 0xeceef0);
        let selected_ink = pick(system.get_highlight_text(), 0xffffff, 0x101114);
        let focus = pick(system.get_highlight(), 0xffffff, 0x101114);
        let width = sidebar_width(main);
        let glass = p.glass;
        let horizontal = glass.is_some() && !compact;
        let height = main.get_size().1 - if glass.is_some() { 0. } else { 2. * edge(&density) };
        let top = if height <= 520. {
            9.
        } else if horizontal {
            (height * 0.127).clamp(72., 100.)
        } else if wide {
            84.
        } else {
            66.
        };
        let footer = if horizontal { 100. } else { 62. };
        let pitch = ((height - top - footer) / 8.).min(if horizontal {
            (height * 0.07).clamp(42., 56.)
        } else if wide {
            70.
        } else {
            58.
        });
        let size = if wide { 25. } else { 21. };
        let mut bar = div()
            .id("navigation")
            .role(Role::TabList)
            .aria_label("Pages")
            .flex()
            .flex_col()
            .flex_none()
            .items_center()
            .w(px(width))
            .h_full()
            .when_some(glass, |el, g| el.bg(g.tint(0x1a19259c, 0xf5f6fb75)).border_r_1().border_color(g.tint(0xffffff20, 0x151a391a)))
            .when(glass.is_none(), |el| el.rounded(px(24.)).bg(p.dock).when(!contrast, |el| el.shadow_lg()))
            .when(contrast, |el| el.border_1().border_color(p.ink))
            .child(
                div()
                    .flex_none()
                    .h(px(top))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(9.))
                    .when_some(main.get_window_icon().render_image().filter(|_| height > 520.), |el, icon| {
                        el.child(img(icon).size(px(if wide { 40. } else { 34. })))
                    })
                    .when(horizontal, |el| {
                        el.child(div().font_weight(FontWeight::BOLD).text_size(px(24.)).line_height(px(32.)).child("noCUE"))
                    }),
            );
        let symbols = ["home", "fan", "light", "screen", "scenes", "devices", "sensors", "settings"];
        for (i, (page, title)) in PAGES.iter().copied().enumerate() {
            let selected = page == self.page;
            let flag = page == Page::Home && shell.get_attention();
            let update = page == Page::Settings && main.global::<SettingsData>().get_has_update();
            let label = if flag { format!("{title}, needs attention") } else { title.to_owned() };
            let color = if selected {
                selected_ink
            } else if horizontal {
                p.ink
            } else {
                p.soft
            };
            let glyph = if let Some(g) = glass { if selected { g.accent() } else { p.soft } } else { color };
            let tab = div()
                .id(("page", i))
                .role(Role::Tab)
                .aria_label(label)
                .aria_selected(selected)
                .track_focus(&self.tabs[i])
                .tab_stop(selected)
                .cursor_pointer()
                .flex()
                .relative()
                .flex_none()
                .items_center()
                .when(horizontal, |el| el.pl(px(14.)).gap(px(12.)).rounded(px(13.)))
                .when(!horizontal, |el| el.flex_col().justify_center().gap(px(if pitch > 49. { 3. } else { 0. })).rounded(px(18.)))
                .w(px(width - if horizontal { 22. } else { 14. }))
                .h(px(pitch - if horizontal { 4. } else { 0. }))
                .when(horizontal, |el| el.mb(px(4.)))
                .text_color(color)
                .text_size(px(if horizontal {
                    if width >= 186. { 16. } else { 15. }
                } else if wide {
                    13.
                } else {
                    12.
                }))
                .line_height(px(if horizontal { 21. } else { 16. }))
                .font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                .when(selected, |el| match glass {
                    Some(g) => g.selection(el),
                    None => el.bg(here),
                })
                .when(!selected, |el| el.hover(move |s| s.text_color(p.ink).bg(here)))
                .focus_visible(move |s| s.border_2().border_color(if selected { selected_ink } else { focus }))
                .on_click(cx.listener(move |root, _, window, cx| root.navigate(i, window, cx)))
                .child(symbols::stroke(symbols[i], glyph, size, if selected { 1.75 } else { 1.5 }))
                .child(title)
                .when(flag || update, |el| {
                    el.child(div().absolute().top(px(6.)).right(px(7.)).rounded_full().size(px(if flag { 12. } else { 6. })).bg(if flag {
                        mood(shell.get_attention_mood(), &system)
                    } else {
                        color
                    }))
                });
            bar = bar.child(tab);
        }
        let reading = shell.get_coolant_with_unit();
        if !reading.is_empty() && horizontal {
            let metric = div()
                .id("coolant-summary")
                .role(Role::Label)
                .aria_label(format!("Coolant {reading}"))
                .flex()
                .items_center()
                .gap(px(11.))
                .w(px(width - 36.))
                .h(px(footer))
                .flex_none()
                .border_t_1()
                .border_color(p.rule)
                .child(symbols::stroke("droplet", p.soft, 25., 1.6))
                .child(
                    div().flex().flex_col().child(div().text_size(px(13.)).line_height(px(18.)).text_color(p.soft).child("Coolant")).child(
                        div()
                            .text_size(px(if width < 166. || reading.chars().count() > 7 { 18. } else { 21. }))
                            .line_height(px(26.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(mood(shell.get_coolant_mood(), &system))
                            .child(reading),
                    ),
                );
            bar = bar.child(div().flex_1()).child(metric);
        } else if !reading.is_empty() {
            bar = bar.child(div().flex_1()).child(
                div()
                    .id("coolant-summary")
                    .role(Role::Label)
                    .aria_label(format!("Coolant {reading}"))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .h(px(62.))
                    .flex_none()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(if wide { 22. } else { 18. }))
                            .line_height(px(24.))
                            .text_color(mood(shell.get_coolant_mood(), &system))
                            .child(shell.get_coolant()),
                    )
                    .child(div().text_size(px(12.)).text_color(p.soft).child("Coolant")),
            );
        }
        bar
    }
}
fn sidebar_width(w: &MainWindow) -> f32 {
    let d = w.global::<Density>();
    if d.get_compact() {
        74.
    } else if w.global::<Theme>().get_glass() {
        (w.get_size().0 * 0.162).clamp(150., 240.)
    } else if d.get_wide() {
        98.
    } else {
        82.
    }
}

fn page_gap(d: &Density) -> f32 {
    if d.get_wide() {
        22.
    } else if d.get_compact() {
        12.
    } else {
        16.
    }
}

/// The same measurements drive the shell, the curve tools and the LED grid.
fn page_width(w: &MainWindow) -> f32 {
    let d = w.global::<Density>();
    let glass = w.global::<Theme>().get_glass();
    let gap = if glass { 0. } else { page_gap(&d) };
    w.get_size().0 - sidebar_width(w) - 2. * edge(&d) - gap
}

fn edge(d: &Density) -> f32 {
    if d.get_wide() {
        18.
    } else if d.get_compact() {
        10.
    } else {
        14.
    }
}

fn ink(c: Color) -> Rgba {
    rgb(u32::from_be_bytes([0, c.red(), c.green(), c.blue()]))
}
fn mood(m: Mood, system: &System) -> Rgba {
    if system.get_contrast() {
        return ink(system.get_window_text());
    }
    rgb(match (m, system.get_dark()) {
        (Mood::Critical, true) => 0xff7f72,
        (Mood::Critical, false) => 0xb42e20,
        (Mood::Warning, true) => 0xffc253,
        (Mood::Warning, false) => 0x8a5500,
        (_, true) => 0xffffff,
        (_, false) => 0x101114,
    })
}
fn title(w: &MainWindow, name: &'static str) -> kit::Node {
    let density = w.global::<Density>();
    let size = if density.get_wide() {
        30.
    } else if density.get_compact() {
        21.
    } else {
        25.
    };
    kit::custom(move |_, _| {
        div()
            .id("page-title")
            .role(Role::Heading)
            .aria_level(1)
            .aria_label(name)
            .pl(px(4.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(px(size))
            .line_height(px(size + 9.))
            .child(name)
            .into_any_element()
    })
}
fn content(main: &MainWindow, page: Page) -> kit::Node {
    let mut nodes = Vec::new();
    if matches!(page, Page::Cooling | Page::Screen | Page::Lighting) && main.global::<WhoseData>().get_is_needed() {
        nodes.push(dialogs::whose(main));
    }
    nodes.push(match page {
        Page::Home => home::page(main),
        Page::Cooling => cooling::page(main),
        Page::Lighting => lighting::page(main),
        Page::Screen => screen::page(main),
        Page::Scenes => scenes::page(main),
        Page::Devices => devices::page(main),
        Page::Sensors => sensors::page(main),
        Page::Settings => settings::page(main),
    });
    kit::col(nodes)
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let size = window.viewport_size();
        let (width, height) = (f32::from(size.width), f32::from(size.height));
        if !window.is_fullscreen()
            && let gpui::Decorations::Client { tiling } = window.window_decorations()
        {
            self.main.set_size(width, (height - frame::HEIGHT).max(0.));
            let body = self.body(window, cx);
            return frame::decorate(body, &self.main, tiling, window).into_any_element();
        }
        self.main.set_size(width, height);
        self.body(window, cx).into_any_element()
    }
}

impl Root {
    fn body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let w = &self.main;
        // Only the active field on this frame may leave a commit behind.
        w.set_pending_number(None);
        let shell = w.global::<ShellData>();
        let page = shell.get_page();
        let system = w.global::<System>();
        let theme = w.global::<Theme>();
        w.set_scale_factor(window.scale_factor());
        w.invoke_relight();
        let q = w.global::<QuestionData>();
        let density = w.global::<Density>();
        let margin = edge(&density);
        let mut root = div()
            .id("noCUE")
            .size_full()
            .overflow_hidden()
            .relative()
            .flex()
            .font_family("Host Grotesk")
            .text_size(px(14.))
            .line_height(px(20.))
            .text_color(ink(theme.get_ink()))
            .bg(ink(theme.get_back()))
            .when(!theme.get_glass() || q.get_open(), |el| el.p(px(margin)).gap(px(page_gap(&density))))
            .on_key_down(cx.listener(Self::key));
        if !system.get_contrast()
            && let Some(image) = w.get_backdrop().render_image()
        {
            root = root.child(img(image).absolute().inset_0().size_full().object_fit(ObjectFit::Fill));
        }
        if self.dragging && (!cx.has_active_drag() || q.get_open()) {
            self.dragging = false;
            w.hold_file(false);
        }
        if q.get_open() {
            window.with_id(PAGES[self.page as usize].1, |win| kit::preserve_focus(win, cx));
            window.with_id("notice", |win| kit::preserve_focus(win, cx));
            // Omit the underlying controls entirely while confirmation is pending.
            // This confines both the tab order and the accessibility tree to the dialog.
            let opening = self.asking != Some(q.get_asked());
            if self.asking.is_none() {
                self.previous = window.focused(cx);
            }
            if opening {
                self.grab.set(None);
                self.dialog_scroll = gpui::ScrollHandle::new();
                self.asking = Some(q.get_asked());
            }
            let (body, entry) =
                window.with_id("dialog", |win| kit::render_dialog(dialogs::question(w), w, win, cx, Some(&self.dialog_scroll)));
            self.entry = entry;
            if opening || window.focused(cx).is_none() {
                self.entry.as_ref().unwrap_or(&self.question).focus(window, cx);
            }
            return root.items_center().justify_center().child(
                div()
                    .id("question")
                    .role(Role::Dialog)
                    .aria_label(q.get_title())
                    .track_focus(&self.question)
                    .w_full()
                    .max_w(px(if q.get_has_entry() { 420. } else { 540. }))
                    .rounded(px(24.))
                    .border_1()
                    .border_color(home::Palette::new(w).rule)
                    .max_h_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.dialog_scroll)
                    .child(body),
            );
        }
        let changed = self.page != page;
        if changed {
            self.grab.set(None);
            self.page = page;
            self.scroll = gpui::ScrollHandle::new();
        }
        if self.asking.take().is_some() {
            self.entry = None;
            self.previous.take().filter(|_| !changed).as_ref().unwrap_or(&self.tabs[page as usize]).focus(window, cx);
        } else if changed || window.focused(cx).is_none() {
            self.tabs[page as usize].focus(window, cx);
        }
        let name = PAGES[page as usize].1;
        let body = window.with_id(name, |win| kit::render_scrollable(content(w, page), w, win, cx, &self.scroll));
        // Put the glass margins inside the scroll viewport so it does not
        // clip the edges and shadows of the panels.
        let inset = if theme.get_glass() { margin } else { 0. };
        let mut right = div().flex().flex_col().flex_1().min_w_0().h_full().gap(px(8.));
        // Cooling alarms and lost connections stay visible when the user
        // scrolls through a long list of devices or settings.
        if shell.get_has_banner() && page != Page::Home {
            let banner = shell.get_banner();
            let color = mood(banner.mood, &system);
            let title = format!("{} · {}", banner.word, banner.title);
            right = right.child(
                div()
                    .id("alert")
                    .role(Role::Alert)
                    .aria_label(format!("{title}. {}", banner.text))
                    .mx(px(inset))
                    .mt(px(inset))
                    .flex_none()
                    .rounded(px(16.))
                    .border_1()
                    .border_color(color)
                    .bg(ink(theme.get_back()))
                    .px(px(16.))
                    .py(px(10.))
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_color(color).child(title))
                    .child(banner.text),
            );
        }
        right = right.child(
            div()
                .id(("body", page as usize))
                .role(Role::TabPanel)
                .aria_label(name)
                .min_h_0()
                .flex_1()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .p(px(inset))
                .child(body),
        );
        if !shell.get_notice().is_empty() {
            let notice = kit::row(vec![
                kit::badge(
                    if shell.get_notice_is_problem() { "Problem" } else { "noCUE" },
                    if shell.get_notice_is_problem() { Mood::Warning } else { Mood::Good },
                ),
                kit::label(shell.get_notice()),
                kit::spacer(),
                kit::button("Dismiss", true, move || shell.invoke_dismiss_notice()),
            ]);
            let notice = window.with_id("notice", |win| kit::render(notice, w, win, cx));
            right = right.child(div().flex_none().px(px(inset)).pb(px(inset)).child(notice));
        }
        root.child(self.sidebar(cx))
            .child(right)
            .child(scroll::bar(self.scroll.clone(), self.grab.clone(), home::Palette::new(w).soft, system.get_contrast()))
            .on_drag_move::<ExternalPaths>(cx.listener(|root, _, _, cx| {
                if !root.dragging {
                    root.dragging = true;
                    root.main.hold_file(true);
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(|root, paths: &ExternalPaths, _, cx| {
                root.dragging = false;
                root.main.hold_file(false);
                root.main.drop_files(paths.paths().to_vec());
                cx.notify();
            }))
    }
}
