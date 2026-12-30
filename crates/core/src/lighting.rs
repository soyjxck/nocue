// SPDX-License-Identifier: GPL-3.0-or-later
use std::time::Duration;

use crate::{color::Rgb, config::LightingConfig, device::LedZone, sensor::SensorSnapshot};

/// Draws lighting effects. No I/O and no clock of its own, so the app previews exactly what the service shows.
pub trait LightingEngine: Send + Sync {
    /// Fills one frame for one device. The same time gives the same picture on every device, so effects line up across them.
    fn render(
        &self,
        config: &LightingConfig,
        device_id: &str,
        zones: &[LedZone],
        sensors: &SensorSnapshot,
        time: Duration,
        frame: &mut [Rgb],
    );

    /// True when the picture only changes with the config or sensors, so frames need not be streamed.
    fn is_still(&self, config: &LightingConfig, device_id: &str, zones: &[LedZone]) -> bool;
}
