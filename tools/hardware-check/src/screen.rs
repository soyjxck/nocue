// SPDX-License-Identifier: GPL-3.0-or-later
//! The pump screen, for eyes and for the clock: every face in turn, as fast as the screen takes them, then brightness and turning.
use std::{
    fs,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use nocue_core::{
    config::{ScreenConfig, ScreenFace},
    device::{DeviceError, DeviceResult, Family, Handback, ScreenDevice, Which},
    hid::HidSystem,
    limit::Stop,
    screen::{MediaLoader, ScreenInput, ScreenMedia, ScreenRenderer, WallClock},
    sensor::{SensorInfo, SensorKind, SensorSnapshot, ids},
};
use nocue_lcd::LcdFamily;
use nocue_screen::{Loader, Renderer};

use crate::{
    Report,
    cooler::{RELEASE, first, guarded, hand_back, limit},
};

const FRAME: Duration = Duration::from_millis(33);

/// `picture` is a file of the user's choice, best an animation.
pub fn check(hid: Arc<dyn HidSystem>, picture: Option<&str>, report: &mut Report) {
    let screens = hid.clone();
    guarded(hid, report, 75, |connector, report| {
        // Nobody else looks after the cooler while iCUE is closed. Nothing is worth waiting for that.
        let result = hand_back(connector, Which::All, RELEASE);
        if !matches!(result, Handback::Done { .. }) {
            return Err(DeviceError::lost(format!("The cooler did not confirm its own mode: {result:?}.")));
        }
        let media = picture.map(|path| {
            let start = Instant::now();
            let file = fs::read(path).map_err(|e| e.to_string());
            let media = file.and_then(|file| Loader.load(&file, &Stop::new()));
            let detail = match &media {
                Ok(media) => format!("{} frames, {:.1?}, loaded in {:.1?}", media.frame_count(), media.duration(), start.elapsed()),
                Err(problem) => problem.clone(),
            };
            report.check("picture", media.is_ok(), detail);
            media
        });
        let screen = first(&LcdFamily::new(screens) as &dyn Family<dyn ScreenDevice>, &limit())?;
        say!("     {}, {:?}, up to {} frames a second", screen.identity().name, screen.size(), screen.max_fps());
        let result = faces(&*screen, media.and_then(Result::ok).as_ref(), report);
        let released = screen.release(&limit());
        report.check("screen handed back", released.is_ok(), released.err().map_or("its own picture is back".into(), |e| e.to_string()));
        screen.close();
        result
    });
}

fn faces(screen: &dyn ScreenDevice, media: Option<&Arc<dyn ScreenMedia>>, report: &mut Report) -> DeviceResult<()> {
    screen.set_brightness(80, &limit())?;
    let face = |face| ScreenConfig { face, ..Default::default() };
    let mut show = Show { screen, renderer: Renderer::new(), begin: Instant::now() };
    show.face("the gauge, its value going up and down", &face(ScreenFace::Gauge), None, 6, report)?;
    show.face("both halves of the double gauge", &face(ScreenFace::Dual), None, 5, report)?;
    show.face("the clock", &face(ScreenFace::Clock), None, 4, report)?;
    if media.is_some() {
        show.face("the picture", &face(ScreenFace::Image), media, 8, report)?;
        let reading = ScreenConfig { show_reading: true, ..face(ScreenFace::Image) };
        show.face("the picture with a reading on it", &reading, media, 5, report)?;
    }
    for rotation in [90, 180, 270] {
        let turned = ScreenConfig { rotation, ..face(ScreenFace::Clock) };
        show.face(&format!("the clock, turned {rotation} degrees clockwise"), &turned, None, 2, report)?;
    }
    for brightness in [0, 25, 50, 100] {
        screen.set_brightness(brightness, &limit())?;
        show.face(&format!("the gauge at {brightness}% brightness"), &face(ScreenFace::Gauge), None, 2, report)?;
    }
    Ok(())
}

struct Show<'a> {
    screen: &'a dyn ScreenDevice,
    renderer: Renderer,
    begin: Instant,
}

impl Show<'_> {
    fn face(
        &mut self,
        what: &str,
        config: &ScreenConfig,
        media: Option<&Arc<dyn ScreenMedia>>,
        seconds: u64,
        report: &mut Report,
    ) -> DeviceResult<()> {
        say!("     now showing: {what}");
        let names = [(ids::COOLANT, "Coolant"), (ids::CPU_TEMPERATURE, "CPU")];
        let sensor_info = names.map(|(id, name)| SensorInfo::new(id, name, SensorKind::Temperature));
        let (start, mut frames, mut largest) = (Instant::now(), 0u32, 0);
        let (mut drawing, mut sending) = (Duration::ZERO, Duration::ZERO);
        while start.elapsed() < Duration::from_secs(seconds) {
            let (next, time) = (Instant::now() + FRAME, self.begin.elapsed());
            let wave = (time.as_secs_f64() * 1.5).sin();
            let values = [(ids::COOLANT.into(), 35.0 + 10.0 * wave), (ids::CPU_TEMPERATURE.into(), 60.0 - 25.0 * wave)];
            let sensors = SensorSnapshot { at: time, values: values.into() };
            let clock = WallClock {
                year: 2026,
                month: 12,
                day: 30,
                weekday: 3,
                hour: 12,
                minute: 34,
                second: (time.as_secs() % 60) as u8,
                millisecond: time.subsec_millis() as u16,
            };
            let input = ScreenInput { config, sensors: &sensors, sensor_info: &sensor_info, media, clock, time, fahrenheit: false };
            let drawn = Instant::now();
            let jpeg = self.renderer.render_jpeg(&input);
            let sent = Instant::now();
            self.screen.show_jpeg(&jpeg, &limit())?;
            (drawing, sending) = (drawing.max(sent - drawn), sending.max(sent.elapsed()));
            (frames, largest) = (frames + 1, largest.max(jpeg.len()));
            thread::sleep(next.saturating_duration_since(Instant::now()));
        }
        let rate = f64::from(frames) / start.elapsed().as_secs_f64();
        report.check(
            "smooth",
            rate > 20.0,
            format_args!(
                "{rate:.0} frames a second, slowest drawing {drawing:.1?}, slowest sending {sending:.1?}, largest {largest} bytes"
            ),
        );
        Ok(())
    }
}
