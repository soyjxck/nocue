// SPDX-License-Identifier: GPL-3.0-or-later
//! Two sound cards have independent clocks. Smooth out small differences in
//! playback speed and bound the backlog even if one endpoint stops advancing.
use nocue_headset::equalizer::{Equalizer, StreamEqualizer};
use std::collections::VecDeque;

type Frame = [f32; 2];
const SILENCE: Frame = [0.0; 2];
pub const RATE: u32 = 48_000;
const RESERVE: usize = 960; // 20 ms, including short Windows notification sounds
const LIMIT: usize = 4_800;

pub struct Processor {
    filter: StreamEqualizer,
    samples: VecDeque<Frame>,
    position: f64,
    drift: f64,
    pub resyncs: u64,
}

impl Processor {
    pub fn new(eq: Equalizer) -> Self {
        Self { filter: eq.into_stream(), samples: VecDeque::with_capacity(LIMIT), position: 0.0, drift: 0.0, resyncs: 0 }
    }

    fn clear(&mut self) {
        self.filter.reset();
        self.samples.clear();
        self.position = 0.0;
        self.drift = 0.0;
    }

    pub fn push(&mut self, frames: &[Frame], discontinuity: bool) {
        if discontinuity || frames.len() > LIMIT - self.samples.len() {
            self.clear();
            self.resyncs = self.resyncs.saturating_add(1);
        }
        if frames.is_empty() {
            return;
        }
        if self.samples.is_empty() {
            self.samples.resize(RESERVE, SILENCE);
        }
        let skip = frames.len().saturating_sub(LIMIT - self.samples.len());
        self.samples.extend(frames.iter().skip(skip).map(|f| f.map(|x| if x.is_finite() { x.clamp(-1.0, 1.0) } else { 0.0 })));
    }

    pub fn pull(&mut self, output: &mut [Frame]) {
        if self.samples.is_empty() {
            output.fill(SILENCE);
            return;
        }
        // Follow the slowly changing queue depth, not the size of one capture packet.
        let depth = self.samples.len().saturating_sub(output.len() / 2) as f64;
        let error = (depth - RESERVE as f64) / f64::from(RATE);
        self.drift += 0.01 * (error.clamp(-0.002, 0.002) - self.drift);
        for frame in &mut *output {
            let Some(a) = self.samples.front().copied() else {
                *frame = SILENCE;
                continue;
            };
            let b = self.samples.get(1).copied().unwrap_or(a);
            *frame = std::array::from_fn(|i| a[i] + (b[i] - a[i]) * self.position as f32);
            self.position += 1.0 + self.drift;
            while self.position >= 1.0 {
                self.samples.pop_front();
                self.position -= 1.0;
            }
        }
        self.filter.process(output);
        if self.samples.is_empty() {
            self.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat() -> Processor {
        Processor::new(Equalizer::new(RATE, [0.0; 10], 0.0).unwrap())
    }

    #[test]
    fn a_short_notification_drains_into_silence_even_without_a_second_packet() {
        let mut p = flat();
        p.push(&[[0.5, -0.25]; 60], true);
        let mut out = [SILENCE; 1440];
        p.pull(&mut out);
        assert!(out[..RESERVE - 1].iter().all(|&f| f == SILENCE));
        assert_eq!(out[RESERVE + 10], [0.5, -0.25]);
        assert!(out[1100..].iter().all(|&f| f == SILENCE));
        p.pull(&mut out);
        assert!(out.iter().all(|&f| f == SILENCE));
    }

    #[test]
    fn discontinuities_discard_old_audio_and_invalid_samples_cannot_poison_the_filter() {
        let mut p = flat();
        p.push(&[[0.7, 0.6]; 480], false);
        p.push(&[[f32::NAN, f32::INFINITY]; 480], true);
        let mut out = [SILENCE; 1500];
        p.pull(&mut out);
        assert!(out.iter().all(|&f| f == SILENCE));
        p.push(&[[8.0, -9.0]; LIMIT * 2], false);
        assert_eq!(p.samples.len(), LIMIT);
        p.pull(&mut out);
        assert_eq!(out[1300], [1.0, -1.0]);
        assert_eq!(p.resyncs, 2);
    }

    #[test]
    fn independent_clocks_run_without_starving_or_growing_the_queue() {
        for skew in [-1, 1] {
            let mut p = flat();
            let mut out = [SILENCE; 240];
            for packet in 0..4000 {
                let n = if packet % 10 == 0 { 240 + skew } else { 240 };
                p.push(&[[0.2, 0.3]; 241][..n as usize], false);
                p.pull(&mut out);
                assert!((400..1500).contains(&p.samples.len()));
            }
            assert_eq!(p.resyncs, 0);
        }
    }
}
