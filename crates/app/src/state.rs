// SPDX-License-Identifier: GPL-3.0-or-later
//! The window owns all of its sections. Controllers and GPUI event handlers
//! can hold a section independently without retaining the entire window.
use super::*;
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::{Rc, Weak},
};

pub trait Global {
    fn for_window(window: &MainWindow) -> Self;
}

// Keep the borrow short. Invoking a callback can synchronously change any
// section, replace handlers or open a confirmation dialog.
macro_rules! section {
    ($name:ident, $state:ident {
        $($field:ident: $ty:ty = $default:expr => $get:ident, $set:ident;)*
    } actions {
        $($action:ident($($arg:ident: $param:ty),*) $(-> $ret:ty)? => $on:ident, $invoke:ident;)*
    }) => {
        #[derive(Clone,Default)]
        pub struct $name(Rc<$state>);
        struct $state {
            $($field: RefCell<$ty>,)*
            $($action: Handler<dyn Fn($($param),*) $(-> $ret)?>,)*
        }
        impl Default for $state {
            fn default() -> Self {
                Self {
                    $($field: RefCell::new($default),)*
                    $($action: RefCell::default(),)*
                }
            }
        }
        impl $name {
            $(
                pub fn $get(&self) -> $ty { self.0.$field.borrow().clone() }
                pub fn $set(&self, value: $ty) { self.0.$field.replace(value); }
            )*
            $(
                pub fn $on(&self, callback: impl Fn($($param),*) $(-> $ret)? + 'static) {
                    self.0.$action.replace(Some(Rc::new(callback)));
                }
                #[allow(clippy::too_many_arguments, reason = "Curve annotations use the measured plot and text bounds")]
                pub fn $invoke(&self, $($arg: $param),*) $(-> $ret)? {
                    let handler = self.0.$action.borrow().clone();
                    handler.map(|f| f($($arg),*)).unwrap_or_default()
                }
            )*
        }
    }
}
type Handler<T> = RefCell<Option<Rc<T>>>;

macro_rules! sections {
    ($($id:ident: $ty:ident,)*) => {
        #[derive(Default)]
        struct Sections { $($id: $ty,)* }
        $(impl Global for $ty {
            fn for_window(window: &MainWindow) -> Self {window.0.sections.$id.clone()}
        })*
    }
}
include!("model.rs");

#[derive(Clone, Default)]
pub struct MainWindow(Rc<WindowState>);
pub struct WeakWindow(Weak<WindowState>);
impl WeakWindow {
    pub fn upgrade(&self) -> Option<MainWindow> {
        self.0.upgrade().map(MainWindow)
    }
}
type Light = dyn Fn(f32, f32, f32, f32, Color, Color);
#[derive(Default)]
struct WindowState {
    sections: Sections,
    size: Cell<(f32, f32)>,
    scale: Cell<f32>,
    hwnd: Cell<isize>,
    active: Cell<bool>,
    visible: Cell<bool>,
    minimized: Cell<bool>,
    backdrop: RefCell<Image>,
    icon: RefCell<Image>,
    light: Handler<Light>,
    drop_files: Handler<dyn Fn(Vec<PathBuf>)>,
    hold_file: Handler<dyn Fn(bool)>,
    pending_number: RefCell<Option<Box<dyn FnOnce()>>>,
}
impl MainWindow {
    pub fn global<T: Global>(&self) -> T {
        T::for_window(self)
    }
    pub fn as_weak(&self) -> WeakWindow {
        WeakWindow(Rc::downgrade(&self.0))
    }
    pub fn set_size(&self, width: f32, height: f32) {
        self.0.size.set((width, height));
        let density = self.global::<Density>();
        density.set_compact(width < 860. || height < 580.);
        density.set_wide(width >= 1560. && height >= 900.);
    }
    pub fn get_size(&self) -> (f32, f32) {
        self.0.size.get()
    }
    pub fn set_scale_factor(&self, v: f32) {
        self.0.scale.set(v)
    }
    pub fn scale_factor(&self) -> f32 {
        self.0.scale.get().max(1.)
    }
    pub fn set_hwnd(&self, v: isize) {
        self.0.hwnd.set(v)
    }
    pub fn hwnd(&self) -> isize {
        self.0.hwnd.get()
    }
    pub fn set_visible(&self, v: bool) {
        self.0.visible.set(v)
    }
    pub fn is_visible(&self) -> bool {
        self.0.visible.get()
    }
    pub fn set_minimized(&self, v: bool) {
        self.0.minimized.set(v)
    }
    pub fn is_minimized(&self) -> bool {
        self.0.minimized.get()
    }
    pub fn set_active(&self, v: bool) {
        self.0.active.set(v)
    }
    pub fn is_active(&self) -> bool {
        self.0.active.get()
    }
    pub fn set_window_icon(&self, v: Image) {
        self.0.icon.replace(v);
    }
    pub fn set_backdrop(&self, v: Image) {
        self.0.backdrop.replace(v);
    }
    pub fn get_window_icon(&self) -> Image {
        self.0.icon.borrow().clone()
    }
    pub fn get_backdrop(&self) -> Image {
        self.0.backdrop.borrow().clone()
    }
    pub fn on_light_moved(&self, f: impl Fn(f32, f32, f32, f32, Color, Color) + 'static) {
        self.0.light.replace(Some(Rc::new(f)));
    }
    pub fn on_drop_files(&self, f: impl Fn(Vec<PathBuf>) + 'static) {
        self.0.drop_files.replace(Some(Rc::new(f)));
    }
    pub fn on_hold_file(&self, f: impl Fn(bool) + 'static) {
        self.0.hold_file.replace(Some(Rc::new(f)));
    }
    pub(crate) fn set_pending_number(&self, commit: Option<Box<dyn FnOnce()>>) {
        self.0.pending_number.replace(commit);
    }
    /// Navigation and window close can discard the editor before GPUI delivers blur.
    pub fn commit_number(&self) {
        let commit = self.0.pending_number.take();
        if let Some(commit) = commit {
            commit();
        }
    }
    pub(crate) fn drop_files(&self, files: Vec<PathBuf>) {
        let f = self.0.drop_files.borrow().clone();
        if let Some(f) = f {
            f(files)
        }
    }
    pub(crate) fn hold_file(&self, hold: bool) {
        let f = self.0.hold_file.borrow().clone();
        if let Some(f) = f {
            f(hold)
        }
    }
    pub fn invoke_relight(&self) {
        let theme = self.global::<Theme>();
        let (width, height) = self.get_size();
        if theme.get_contrast() || width <= 0. || height <= 0. {
            return;
        }
        let center = match self.global::<ShellData>().get_page() {
            Page::Home => 0.27,
            Page::Lighting => 0.30,
            Page::Screen => 0.47,
            Page::Devices if !self.global::<DevicesData>().get_is_open() => 0.42,
            _ => 0.18,
        };
        let f = self.0.light.borrow().clone();
        if let Some(f) = f {
            f(width, height, width * 0.5 + 55., height * center, theme.get_back(), theme.get_pool())
        }
    }
}
pub struct Theme(System);
impl Global for Theme {
    fn for_window(window: &MainWindow) -> Self {
        Self(window.global())
    }
}
impl Theme {
    pub fn get_contrast(&self) -> bool {
        self.0.get_contrast()
    }
    pub fn get_dark(&self) -> bool {
        self.0.get_dark()
    }
    /// Respect the platform's contrast palette even in manually selected modes.
    pub fn get_glass(&self) -> bool {
        self.0.get_glass() && !self.get_contrast()
    }
    fn pick(&self, contrast: Color, dark: u32, light: u32) -> Color {
        if self.get_contrast() {
            contrast
        } else if self.get_dark() {
            Color::hex(dark)
        } else {
            Color::hex(light)
        }
    }
    pub fn get_back(&self) -> Color {
        if self.get_glass() {
            Color::hex(if self.get_dark() { 0x101017 } else { 0xf5f6fb })
        } else {
            self.pick(self.0.get_window(), 0x0b0c0e, 0xdcdee1)
        }
    }
    pub fn get_pool(&self) -> Color {
        self.pick(self.0.get_window(), 0x2c2d2f, 0xf6f8fb)
    }
    pub fn get_ink(&self) -> Color {
        self.pick(self.0.get_window_text(), 0xffffff, 0x101114)
    }
}
