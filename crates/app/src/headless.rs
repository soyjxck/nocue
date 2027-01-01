// SPDX-License-Identifier: GPL-3.0-or-later
//! Simulated time and GPUI windows for the demo renderer and the app tests.
//! Most tests need only the window's model. Open a test window on first input or
//! inspection, and allocate a platform renderer only when producing PNG files.

use std::{
    cell::{Cell, OnceCell, RefCell},
    fs::File,
    io::BufWriter,
    path::Path,
    sync::Arc,
    time::Duration,
};

use gpui::{
    AppContext as _, BgraImage, MouseButton, MouseExitEvent, Pixels, PlatformHeadlessRenderer, PlatformTextSystem, Point, TestAppContext,
    VisualTestContext, point, px, size,
};
use nocue_window::{MainWindow, Root};

thread_local! {
    static CLOCK: Cell<Duration> = const { Cell::new(Duration::ZERO) };
}

pub fn install() -> Result<(), String> {
    CLOCK.try_with(|clock| clock.set(Duration::ZERO)).map_err(|e| e.to_string())?;
    crate::runtime::reset_timers();
    Ok(())
}

pub fn now() -> Duration {
    CLOCK.get()
}

/// Advance both clocks in small steps so callbacks see their own firing time.
pub fn pass(time: Duration) {
    crate::runtime::advance_timers(Duration::ZERO);
    let end = now() + time;
    while now() < end {
        let step = (end - now()).min(Duration::from_millis(10));
        CLOCK.set(now() + step);
        crate::runtime::advance_timers(step);
    }
}

/// The letters of the real window, and what draws it into memory.
#[cfg(windows)]
mod platform {
    use super::*;

    pub fn text_system() -> Result<Arc<dyn PlatformTextSystem>, String> {
        gpui_platform_windows::text_system().map_err(|error| format!("Could not start DirectWrite. {error}"))
    }

    pub fn renderer() -> gpui::Result<Box<dyn PlatformHeadlessRenderer>> {
        Ok(Box::new(gpui_platform_windows::D3D11HeadlessRenderer::new()?))
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;

    pub fn text_system() -> Result<Arc<dyn PlatformTextSystem>, String> {
        // The same last resort as in the real window.
        Ok(Arc::new(gpui_renderer_wgpu::CosmicTextSystem::new("IBM Plex Sans")))
    }

    pub fn renderer() -> gpui::Result<Box<dyn PlatformHeadlessRenderer>> {
        Ok(Box::new(gpui_renderer_wgpu::WgpuHeadlessRenderer::new()?))
    }
}

pub struct Screen {
    main: MainWindow,
    view: OnceCell<RefCell<VisualTestContext>>,
    drawn_at: Cell<Duration>,
}

impl Screen {
    pub fn new(main: &MainWindow, (width, height): (f32, f32), scale: f32) -> Self {
        main.set_scale_factor(scale);
        main.set_size(width, height);
        main.set_visible(true);
        main.set_active(true);
        Self { main: main.clone(), view: OnceCell::new(), drawn_at: Cell::new(now()) }
    }

    fn open(&self, render: bool) -> Result<RefCell<VisualTestContext>, String> {
        let (width, height) = self.main.get_size();
        // Opening can draw the first frame at the test platform's default DPI.
        // Keep the requested scale before Root writes those measurements back.
        let scale = self.main.scale_factor();
        let mut builder = TestAppContext::builder().with_seed(0).with_text_system(platform::text_system()?);
        if render {
            builder = builder.with_renderer_factory(|| platform::renderer().map(Some));
        }
        let app = builder.build();
        let view = app
            .open_headless_window(size(px(width), px(height)), |window, cx| cx.new(|cx| Root::new(self.main.clone(), window, cx)))
            .map_err(|error| format!("Could not open the offscreen window. {error}"))?;
        let mut cx = VisualTestContext::from_window(view.into(), &app);
        // open_headless_window starts inactive. GPUI delivers focus and blur
        // callbacks only for the active window of this simulated platform.
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        cx.simulate_scale_factor_change(scale);
        cx.simulate_accessibility_activation();
        // The first layout reports the available space for the hardware and
        // pump previews. A second frame then contains their measured targets.
        for _ in 0..2 {
            cx.update(|window, cx| window.draw(cx));
            cx.run_until_parked();
        }
        self.drawn_at.set(now());
        Ok(RefCell::new(cx))
    }

    /// Set up the renderer before the shot's mouse and keyboard preparation.
    pub fn prepare_capture(&self) -> Result<(), String> {
        self.view.set(self.open(true)?).map_err(|_| "The window was opened before its renderer was ready.".to_string())
    }

    pub fn with<R>(&self, run: impl FnOnce(&mut VisualTestContext) -> R) -> R {
        let view = self.view.get_or_init(|| self.open(false).expect("an in-memory GPUI window"));
        run(&mut view.borrow_mut())
    }

    pub fn refresh(&self) {
        let Some(view) = self.view.get() else { return };
        let mut cx = view.borrow_mut();
        let elapsed = now().saturating_sub(self.drawn_at.replace(now()));
        cx.advance_clock(elapsed);
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx);
        });
        cx.run_until_parked();
    }

    /// The test platform returns the complete AccessKit tree for the last frame.
    pub fn tree(&self) -> Option<gpui::accesskit::TreeUpdate> {
        self.refresh();
        self.with(|cx| cx.update(|window, _| window.last_a11y_tree_update().cloned()))
    }

    pub fn control(&self, role: gpui::Role, name: &str) -> Option<gpui::accesskit::Node> {
        self.tree()?
            .nodes
            .into_iter()
            .map(|(_, node)| node)
            .find(|node| node.role() == role && node.label().is_some_and(|label| label.starts_with(name)))
    }

    pub fn middle(&self, node: &gpui::accesskit::Node) -> Option<Point<Pixels>> {
        let at = node.bounds()?;
        let scale = self.main.scale_factor();
        Some(point(px((at.x0 + at.x1) as f32 / (2.0 * scale)), px((at.y0 + at.y1) as f32 / (2.0 * scale))))
    }

    pub fn position(&self, x: f32, y: f32) -> Point<Pixels> {
        let (width, height) = self.main.get_size();
        point(px(width * x), px(height * y))
    }

    pub fn scroll(&self, pixels: f32) {
        self.with(|cx| cx.simulate_scroll(self.position(0.65, 0.5), point(px(0.0), px(pixels))));
    }

    pub fn leave(&self) {
        self.with(|cx| cx.simulate_event(MouseExitEvent::default()));
    }

    pub fn click(&self, at: Point<Pixels>, button: MouseButton) {
        self.with(|cx| {
            cx.simulate_mouse_move(at, None, Default::default());
            cx.simulate_mouse_down(at, button, Default::default());
            cx.simulate_mouse_up(at, button, Default::default());
        });
    }

    pub fn picture(&self) -> Result<BgraImage, String> {
        self.refresh();
        self.with(|cx| cx.update(|window, cx| window.capture_screenshot(cx))).map_err(|e| format!("Could not draw the window. {e}"))
    }
}

pub fn save(picture: BgraImage, path: &Path) -> std::io::Result<()> {
    encode(picture, BufWriter::new(File::create(path)?))
}

fn encode(picture: BgraImage, output: impl std::io::Write) -> std::io::Result<()> {
    let size = picture.size();
    let mut pixels = picture.into_bytes();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let mut encoder = png::Encoder::new(output, size.width.into(), size.height.into());
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&pixels)?;
    writer.finish()?;
    Ok(())
}

#[test]
fn png_keeps_device_dimensions_and_straight_alpha_and_swaps_blue_with_red() {
    let frame = BgraImage::from_bgra(2, 1, vec![4, 8, 32, 64, 0, 1, 255, 255]).expect("two pixels");
    let mut encoded = Vec::new();
    encode(frame, &mut encoded).expect("encode frame");
    let mut decoder = png::Decoder::new(std::io::Cursor::new(encoded)).read_info().expect("a PNG");
    let mut rgba = [0; 8];
    let info = decoder.next_frame(&mut rgba).expect("the first frame");
    assert_eq!((info.width, info.height, info.color_type), (2, 1, png::ColorType::Rgba));
    assert_eq!(rgba, [32, 8, 4, 64, 255, 1, 0, 255]);
}
