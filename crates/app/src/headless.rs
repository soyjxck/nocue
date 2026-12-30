// SPDX-License-Identifier: GPL-3.0-or-later
//! Windows that exist only in memory, drawn by the same renderer as the real one, with time that moves only when told to. For pictures
//! and tests: nothing appears on screen.

use std::{
    cell::{Cell, RefCell},
    fs::File,
    io::BufWriter,
    path::Path,
    rc::Rc,
    time::Duration,
};

use slint::{
    PhysicalSize, PlatformError, Rgb8Pixel, SharedPixelBuffer,
    platform::{
        Platform, WindowAdapter, WindowEvent,
        software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
    },
};

thread_local! {
    static CLOCK: Cell<Duration> = const { Cell::new(Duration::ZERO) };
    static NEWEST: RefCell<Option<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(None) };
}

struct Memory;

impl Platform for Memory {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        NEWEST.set(Some(window.clone()));
        Ok(window)
    }

    fn duration_since_start(&self) -> Duration {
        CLOCK.get()
    }
}

/// Every window made on this thread from now on lives in memory.
pub fn install() -> Result<(), PlatformError> {
    slint::platform::set_platform(Box::new(Memory)).map_err(|e| PlatformError::Other(e.to_string()))
}

pub fn now() -> Duration {
    CLOCK.get()
}

/// Lets time pass for timers and animations.
pub fn pass(time: Duration) {
    let end = CLOCK.get() + time;
    loop {
        slint::platform::update_timers_and_animations();
        if CLOCK.get() >= end {
            return;
        }
        // From one timer to the next, but in small steps where something moves.
        let next =
            slint::platform::duration_until_next_timer_update().unwrap_or(time).clamp(Duration::from_millis(1), Duration::from_millis(50));
        CLOCK.set((CLOCK.get() + next).min(end));
    }
}

/// The window that was made last.
pub fn newest() -> Option<Rc<MinimalSoftwareWindow>> {
    NEWEST.take()
}

/// `width` and `height` are logical pixels.
pub fn resize(window: &MinimalSoftwareWindow, width: f32, height: f32, scale: f32) {
    let _ = window.window().dispatch_event_with_result(WindowEvent::ScaleFactorChanged { scale_factor: scale });
    window.set_size(PhysicalSize::new((width * scale).round() as u32, (height * scale).round() as u32));
}

pub fn picture(window: &MinimalSoftwareWindow) -> SharedPixelBuffer<Rgb8Pixel> {
    slint::platform::update_timers_and_animations();
    let size = WindowAdapter::size(window);
    let mut buffer = SharedPixelBuffer::new(size.width, size.height);
    window.request_redraw();
    window.draw_if_needed(|renderer| {
        renderer.render(buffer.make_mut_slice(), size.width as usize);
    });
    buffer
}

pub fn save(picture: &SharedPixelBuffer<Rgb8Pixel>, path: &Path) -> std::io::Result<()> {
    let mut encoder = png::Encoder::new(BufWriter::new(File::create(path)?), picture.width(), picture.height());
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(picture.as_bytes())?;
    writer.finish()?;
    Ok(())
}
