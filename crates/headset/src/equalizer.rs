// SPDX-License-Identifier: GPL-3.0-or-later
// Adapted from OpenLinkHub, Nikola Jurkovic, src/audio/audio.c, biquad_set_peaking_coeff,
// biquad_process and band centres (GPL-3.0-or-later). Q matches the noCUE browser preview.
//! Stereo PCM equalizer. Its caller supplies the audio, sample rate and stream lifetime.
//! This module does not open an endpoint or send any commands to a headset.
use std::f64::consts::TAU;

pub const FREQUENCIES: [u32; 10] = [32, 64, 125, 250, 500, 1_000, 2_000, 4_000, 8_000, 16_000];
pub const SAMPLE_RATES: std::ops::RangeInclusive<u32> = 44_100..=192_000;
const INVALID: &str = "Choose an unedited noCUE preset with Keep channel layout.";
pub const MAX_PRESET_BYTES: usize = 4096;

#[derive(Default, Clone, Copy)]
struct Delay {
    first: f64,
    second: f64,
}

struct Band {
    b0: f64,
    b1: f64,
    b2: f64,
    a2: f64,
    delay: [Delay; 2],
}

impl Band {
    fn new(rate: u32, hz: u32, gain: f64) -> Self {
        let (sin, cos) = (TAU * f64::from(hz) / f64::from(rate)).sin_cos();
        let alpha = sin / (2.0 * 1.4);
        let amplitude = 10_f64.powf(gain / 40.0);
        let a0 = 1.0 + alpha / amplitude;
        Self {
            b0: (1.0 + alpha * amplitude) / a0,
            b1: -2.0 * cos / a0,
            b2: (1.0 - alpha * amplitude) / a0,
            a2: (1.0 - alpha / amplitude) / a0,
            delay: [Delay::default(); 2],
        }
    }

    fn apply(&mut self, frame: &mut [f64; 2]) {
        for (x, state) in frame.iter_mut().zip(&mut self.delay) {
            let y = self.b0 * *x + state.first;
            // For a peaking filter the normalized coefficients a1 and b1 are equal.
            state.first = self.b1 * (*x - y) + state.second;
            state.second = self.b2 * *x - self.a2 * y;
            *x = y;
        }
    }
}

pub struct Equalizer {
    bands: Vec<Band>,
    gain: f64,
    rate: u32,
}

/// A validated EQ-only export shared by the software filter and endpoint controllers.
pub struct Preset<'a> {
    pub name: &'a str,
    bands: [f64; 10],
    trim: f64,
}

impl Equalizer {
    /// Gains in dB, low to high. Trim is additional attenuation, in dB.
    pub fn new(rate: u32, bands: [f64; 10], trim: f64) -> Result<Self, &'static str> {
        if !SAMPLE_RATES.contains(&rate) {
            return Err("Use a sample rate from 44100 to 192000 Hz.");
        }
        if !(0.0..=12.0).contains(&trim) || bands.iter().any(|db| !(-12.0..=12.0).contains(db)) {
            return Err("Choose gains between -12 and 12 dB and extra reduction between 0 and 12 dB.");
        }
        let cut = bands.into_iter().fold(0.0_f64, f64::max) + trim;
        let bands = FREQUENCIES.into_iter().zip(bands).filter(|(_, db)| *db != 0.0).map(|(hz, db)| Band::new(rate, hz, db)).collect();
        Ok(Self { bands, gain: 10_f64.powf(-cut / 20.0), rate })
    }

    /// Read the EQ-only subset of the offline editor's .txt exports. This is deliberately
    /// not a configuration interpreter. Reject other stages, routing, includes and commands.
    pub fn from_preset(rate: u32, text: &str) -> Result<Self, &'static str> {
        let preset = Preset::parse(text)?;
        Self::new(rate, preset.bands, preset.trim)
    }
}

impl<'a> Preset<'a> {
    pub fn parse(text: &'a str) -> Result<Self, &'static str> {
        if text.len() > MAX_PRESET_BYTES {
            return Err(INVALID);
        }
        let mut lines = text.lines();
        let header = lines.next().ok_or(INVALID)?;
        let (name, rest) =
            header.strip_prefix("# noCUE headset v1 {\"name\":\"").and_then(|s| s.split_once("\",\"bands\":[")).ok_or(INVALID)?;
        if name.is_empty()
            || name.len() > 32
            || name.trim() != name
            || !name.bytes().all(|c| c.is_ascii_alphanumeric() || b" _-".contains(&c))
        {
            return Err(INVALID);
        }
        let (values, trim) = rest.strip_suffix(",\"mix\":\"off\"}").and_then(|s| s.split_once("],\"trim\":")).ok_or(INVALID)?;
        let number = |s: &str| {
            s.parse::<f64>().ok().filter(|v| (-12.0..=12.0).contains(v) && (v * 2.0).fract() == 0.0 && v.to_string() == s).ok_or(INVALID)
        };
        let trim = number(trim)?;
        if trim < 0.0 {
            return Err(INVALID);
        }
        let mut values = values.split(',');
        let mut bands = [0.0; 10];
        for db in &mut bands {
            *db = number(values.next().ok_or(INVALID)?)?;
        }
        if values.next().is_some() || lines.next() != Some("# Include last under your headset playback Device selector in Equalizer APO.") {
            return Err(INVALID);
        }
        // Refuse a profile if the displayed filter commands and the stored settings disagree.
        let cut = bands.into_iter().fold(0.0_f64, f64::max) + trim;
        let active = bands.iter().any(|db| *db != 0.0);
        if active || cut != 0.0 {
            if lines.next() != Some("Stage: post-mix") || lines.next() != Some("Channel: all") {
                return Err(INVALID);
            }
            if cut != 0.0 && lines.next() != Some(format!("Preamp: -{cut} dB").as_str()) {
                return Err(INVALID);
            }
            if active {
                let eq = FREQUENCIES.into_iter().zip(bands).map(|(hz, db)| format!("{hz} {db}")).collect::<Vec<_>>().join("; ");
                if lines.next() != Some(format!("GraphicEQ: {eq}").as_str()) {
                    return Err(INVALID);
                }
            }
        } else if lines.next() != Some("# Bypass. No filters are active.") {
            return Err(INVALID);
        }
        if lines.next().is_some() {
            return Err(INVALID);
        }
        Ok(Self { name, bands, trim })
    }

    /// Hardware EQ may have no preamp. Apply headroom and trim once, before mapping bands.
    pub fn attenuated_bands(&self) -> [f64; 10] {
        let reduction = self.bands.into_iter().fold(0.0_f64, f64::max) + self.trim;
        self.bands.map(|db| db - reduction)
    }
}

impl Equalizer {
    fn filter(&mut self, frame: [f32; 2]) -> [f64; 2] {
        let mut samples = frame.map(|v| if v.is_finite() { f64::from(v) * self.gain } else { 0.0 });
        for band in &mut self.bands {
            band.apply(&mut samples);
        }
        samples
    }

    // Silent packets can continue for hours. Clear inaudible tails before
    // rounding traps the recursive filter in costly subnormal arithmetic.
    fn clear_tails(&mut self) {
        for band in &mut self.bands {
            for delay in &mut band.delay {
                if delay.first.abs().max(delay.second.abs()) < 1e-30 {
                    *delay = Delay::default();
                }
            }
        }
    }

    /// Process full-scale stereo frames in place, preserving filter history across blocks.
    /// Non-finite input is silence. The return value counts clipped output samples.
    pub fn process(&mut self, frames: &mut [[f32; 2]]) -> usize {
        let mut clips = 0;
        for frame in frames {
            *frame = self.filter(*frame).map(|sample| {
                clips += usize::from(sample.abs() > 1.0);
                sample.clamp(-1.0, 1.0) as f32
            });
        }
        self.clear_tails();
        clips
    }

    /// Start a fresh stream with input checks and stereo-linked sample peak limiting.
    /// The existing file filter deliberately keeps its original hard clipping behaviour.
    pub fn into_stream(mut self) -> StreamEqualizer {
        self.reset();
        let recovery = 1.0 - (-1.0 / (0.050 * f64::from(self.rate))).exp();
        StreamEqualizer { eq: self, recovery, level: 1.0, counts: StreamCounts::default() }
    }

    /// Discard the previous track's history on a seek or a new stream.
    pub fn reset(&mut self) {
        for band in &mut self.bands {
            band.delay = [Delay::default(); 2];
        }
    }
}

/// Totals since the start of the stream or the last reset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StreamCounts {
    pub nonfinite_samples: u64,
    pub clamped_samples: u64,
    /// Frames whose peak after EQ exceeded full scale, excluding the recovery tail.
    pub peak_frames: u64,
}

/// A block-independent stereo processor for playback hosts. No allocation or I/O in process.
pub struct StreamEqualizer {
    eq: Equalizer,
    recovery: f64,
    level: f64,
    counts: StreamCounts,
}

impl StreamEqualizer {
    /// Process normalized left/right frames in place. Reject extreme input before it can
    /// enter the recursive filters. Apply the same gain to both ears without lookahead.
    pub fn process(&mut self, frames: &mut [[f32; 2]]) {
        for frame in frames {
            let input = frame.map(|x| {
                if !x.is_finite() {
                    self.counts.nonfinite_samples = self.counts.nonfinite_samples.saturating_add(1);
                    0.0
                } else if x.abs() > 1.0 {
                    self.counts.clamped_samples = self.counts.clamped_samples.saturating_add(1);
                    x.clamp(-1.0, 1.0)
                } else {
                    x
                }
            });
            let samples = self.eq.filter(input);
            let [left, right] = samples;
            let peak = left.abs().max(right.abs());
            // Immediate attack, 50 ms exponential recovery. Individual channel clipping
            // would pull the stereo image towards the quieter side.
            self.level += (1.0 - self.level) * self.recovery;
            if peak > 1.0 {
                self.counts.peak_frames = self.counts.peak_frames.saturating_add(1);
                self.level = self.level.min(1.0 / peak);
            }
            *frame = samples.map(|v| (v * self.level).clamp(-1.0, 1.0) as f32);
        }
        self.eq.clear_tails();
    }

    pub fn counts(&self) -> StreamCounts {
        self.counts
    }

    /// Call on seek or track change to discard filter history, gain reduction and counts.
    pub fn reset(&mut self) {
        self.eq.reset();
        self.level = 1.0;
        self.counts = StreamCounts::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const DIALOGUE: &str = include_str!("../../../integrations/audio/noCUE-Dialogue.txt");

    #[test]
    fn hardware_bands_include_preamp_and_trim_once() {
        let custom = DIALOGUE.replace("\"trim\":0", "\"trim\":1.5").replace("Preamp: -3", "Preamp: -4.5");
        let preset = Preset::parse(&custom).unwrap();
        assert_eq!(preset.name, "Dialogue");
        assert_eq!(preset.attenuated_bands(), [-8.5, -7.5, -6.5, -5.5, -4.5, -2.5, -1.5, -2.5, -4.5, -5.5]);
        let bad = DIALOGUE.replace("\"trim\":0", "\"trim\":-1").replace("Preamp: -3", "Preamp: -2");
        assert!(Preset::parse(&bad).is_err());
    }

    #[test]
    fn reads_the_shipped_eq_and_rejects_mixed_corrupt_and_unbounded_files() {
        let mut direct = Equalizer::new(48_000, [-4., -3., -2., -1., 0., 2., 3., 2., 0., -1.], 0.).unwrap();
        let mut parsed = Equalizer::from_preset(48_000, DIALOGUE).unwrap();
        let mut a = [[0.1, -0.15]; 128];
        let mut b = a;
        direct.process(&mut a);
        parsed.process(&mut b);
        assert_eq!(a, b);
        for bad in [
            include_str!("../../../integrations/audio/noCUE-Surround-51.txt").to_string(),
            DIALOGUE.replace("32 -4", "32 -6"),
            DIALOGUE.replace("-4,-3", "NaN,-3"),
            DIALOGUE.replace("-4,-3", "-3"),
            DIALOGUE.replace("Preamp: -3", "Preamp: +3"),
            format!("{DIALOGUE}Include: bad"),
            " ".repeat(MAX_PRESET_BYTES + 1),
        ] {
            assert!(Equalizer::from_preset(48_000, &bad).is_err());
        }
    }

    #[test]
    fn flat_is_exact_and_nonfinite_input_does_not_poison_the_filter() {
        let mut eq = Equalizer::new(48_000, [0.; 10], 0.).unwrap();
        let mut frames = [[0.25, -0.5], [f32::INFINITY, f32::NAN], [1.5, -2.0]];
        assert_eq!(eq.process(&mut frames), 2);
        assert_eq!(frames, [[0.25, -0.5], [0., 0.], [1., -1.]]);
        for rate in [0, 32000, u32::MAX] {
            assert!(Equalizer::new(rate, [0.; 10], 0.).is_err());
        }
        for bad in [-13., 13., f64::NAN, f64::INFINITY] {
            assert!(Equalizer::new(48_000, [bad; 10], 0.).is_err());
            assert!(Equalizer::new(48_000, [0.; 10], bad).is_err());
        }
        let mut eq = Equalizer::new(48_000, [12.; 10], 2.).unwrap();
        let mut frames = [[0.0, f32::NAN]; 256];
        frames[0][0] = 0.25;
        let mut split = frames;
        eq.process(&mut frames);
        eq.reset();
        for chunk in split.chunks_mut(17) {
            eq.process(chunk);
        }
        assert_eq!(frames, split);
        assert!(frames.iter().all(|[l, r]| l.is_finite() && *r == 0.));
        assert!(frames[1][0] != 0.);
    }

    #[test]
    fn silent_packets_clear_filter_history_in_both_processors() {
        let mut file = Equalizer::from_preset(48_000, DIALOGUE).unwrap();
        let mut stream = Equalizer::from_preset(48_000, DIALOGUE).unwrap().into_stream();
        file.process(&mut [[0.8, -0.5]]);
        stream.process(&mut [[0.8, -0.5]]);
        let silent = |eq: &Equalizer| eq.bands.iter().flat_map(|b| &b.delay).all(|s| s.first == 0. && s.second == 0.);
        assert!(!silent(&file) && !silent(&stream.eq));
        for _ in 0..300 {
            file.process(&mut [[0.; 2]; 480]);
            stream.process(&mut [[0.; 2]; 480]);
        }
        assert!(silent(&file) && silent(&stream.eq));
    }

    #[test]
    fn stream_rejects_bad_samples_before_they_enter_the_filters() {
        let mut stream = Equalizer::from_preset(48_000, DIALOGUE).unwrap().into_stream();
        let mut frames = [[0.; 2]; 512];
        frames[0] = [f32::MAX, f32::NAN];
        frames[1] = [-3.0, f32::NEG_INFINITY];
        let mut reference = frames;
        reference[0] = [1.0, 0.0];
        reference[1] = [-1.0, 0.0];
        stream.process(&mut frames);
        assert_eq!(stream.counts(), StreamCounts { nonfinite_samples: 2, clamped_samples: 2, peak_frames: 0 });
        stream.reset();
        assert_eq!(stream.counts(), StreamCounts::default());
        stream.process(&mut reference);
        assert_eq!(frames, reference);
    }

    #[test]
    fn stream_catches_overlapping_boosts_without_moving_the_stereo_image() {
        for rate in [44_100, 48_000, 192_000] {
            let mut eq = Equalizer::new(rate, [12.; 10], 0.).unwrap();
            let mut tone: Vec<_> = (0..rate / 20)
                .map(|n| {
                    let x = (TAU * 1_000.0 * f64::from(n) / f64::from(rate)).sin() as f32;
                    [x, -0.25 * x]
                })
                .collect();
            let mut split = tone.clone();
            let mut clipped = tone.clone();
            let clips = eq.process(&mut clipped);
            assert!(clips > 0);
            let mut stream = eq.into_stream();
            stream.process(&mut tone);
            assert_eq!(stream.counts().peak_frames, clips as u64);
            assert!(tone.iter().all(|[l, r]| l.abs() <= 1.0 && *r == -0.25 * l));
            assert!(tone.iter().any(|[l, _]| l.abs() == 1.0));
            let reduced = stream.level;
            assert!(reduced < 1.0);
            stream.process(&mut vec![[0.; 2]; (rate / 2) as usize]);
            assert!(stream.level > 0.9999);
            stream.reset();
            for block in split.chunks_mut(7) {
                stream.process(block);
            }
            assert_eq!(split, tone);
            assert_eq!(stream.level, reduced);
        }
    }

    #[test]
    fn centre_frequency_has_requested_gain_after_headroom_and_trim() {
        for rate in [44_100, 48_000, 96_000, 192_000] {
            for (i, hz) in FREQUENCIES.into_iter().enumerate() {
                let mut gains = [0.; 10];
                gains[i] = if i % 2 == 0 { 6. } else { -6. };
                let mut eq = Equalizer::new(rate, gains, 1.5).unwrap();
                let mut signal: Vec<_> =
                    (0..rate / 2).map(|n| [0.1 * (TAU * f64::from(hz) * f64::from(n) / f64::from(rate)).sin() as f32, 0.]).collect();
                let power = |frames: &[[f32; 2]]| frames.iter().skip(frames.len() / 2).map(|v| f64::from(v[0]).powi(2)).sum::<f64>();
                let before = power(&signal);
                assert_eq!(eq.process(&mut signal), 0);
                let db = 10. * (power(&signal) / before).log10();
                assert!((db - (gains[i].min(0.) - 1.5)).abs() < 0.01, "{hz} Hz, {db} dB");
            }
        }
    }
}
