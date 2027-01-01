// SPDX-License-Identifier: GPL-3.0-or-later
//! Headerless interleaved stereo PCM. The host sets the clock and provides both pipes.
use super::invalid;
use nocue_headset::equalizer::{StreamCounts, StreamEqualizer};
use std::io::{self, Read, Write};

const BLOCK: usize = 256;
const INCOMPLETE: &str = "The PCM stream ended partway through a stereo frame.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Format {
    S16le,
    F32le,
}

impl Format {
    pub(super) fn filter(self, input: impl Read, output: impl Write, eq: StreamEqualizer) -> io::Result<StreamCounts> {
        match self {
            Self::S16le => pump(
                input,
                output,
                eq,
                |bytes| f32::from(i16::from_le_bytes(bytes)) / 32768.0,
                |value| ((value * 32768.0).round() as i16).to_le_bytes(),
            ),
            Self::F32le => pump(input, output, eq, f32::from_le_bytes, f32::to_le_bytes),
        }
    }
}

fn pump<const N: usize>(
    mut input: impl Read,
    mut output: impl Write,
    mut eq: StreamEqualizer,
    decode: impl Fn([u8; N]) -> f32,
    encode: impl Fn(f32) -> [u8; N],
) -> io::Result<StreamCounts> {
    let frame_bytes = 2 * N;
    let mut frames = [[0.0; 2]; BLOCK];
    let mut storage = [0; BLOCK * 8];
    let bytes = &mut storage[..BLOCK * frame_bytes];
    let mut pending = 0;
    loop {
        // Never wait for a full block. A host may wait for our reply before sending
        // another frame. Carry at most one incomplete frame across reads.
        let n = match input.read(&mut bytes[pending..]) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if n == 0 {
            return if pending == 0 { Ok(eq.counts()) } else { Err(invalid(INCOMPLETE)) };
        }
        let used = pending + n;
        let count = used / frame_bytes;
        pending = used % frame_bytes;
        if count == 0 {
            continue;
        }
        let (data, tail) = bytes[..used].split_at_mut(count * frame_bytes);
        let block = &mut frames[..count];
        let (samples, _) = data.as_chunks_mut::<N>();
        for (value, &sample) in block.iter_mut().flatten().zip(samples.iter()) {
            *value = decode(sample);
        }
        eq.process(block);
        for (sample, &value) in samples.iter_mut().zip(block.iter().flatten()) {
            *sample = encode(value);
        }
        output.write_all(data)?;
        output.flush()?;
        data[..pending].copy_from_slice(tail);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nocue_headset::equalizer::Equalizer;
    use std::cell::Cell;
    use std::io::ErrorKind;

    fn flat() -> StreamEqualizer {
        Equalizer::new(48_000, [0.; 10], 0.).unwrap().into_stream()
    }

    struct Fragments<'a> {
        input: &'a [u8],
        limit: usize,
        interrupted: bool,
    }

    impl Read for Fragments<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if std::mem::take(&mut self.interrupted) {
                return Err(ErrorKind::Interrupted.into());
            }
            let n = buf.len().min(self.limit);
            self.input.read(&mut buf[..n])
        }
    }

    #[test]
    fn signed_stereo_is_exact_at_full_scale_and_across_odd_reads() {
        let bytes: Vec<_> = [i16::MIN, i16::MAX, -73, 42, 0, -1].into_iter().cycle().take(2070).flat_map(i16::to_le_bytes).collect();
        for limit in [1, 2, 3, 4, 7, 19, 1023, 1024] {
            let mut output = vec![];
            let input = Fragments { input: &bytes, limit, interrupted: true };
            assert_eq!(Format::S16le.filter(input, &mut output, flat()).unwrap(), StreamCounts::default());
            assert_eq!(output, bytes);
        }
    }

    #[test]
    fn float_input_matches_the_host_processor_for_every_split() {
        let mut signal = vec![[0.; 2]; 777];
        signal[0] = [f32::MAX, f32::INFINITY];
        signal[255] = [-0.5, 0.25];
        signal[256] = [f32::NAN, -2.0];
        let encode = |frames: &[[f32; 2]]| frames.iter().flatten().copied().flat_map(f32::to_le_bytes).collect::<Vec<_>>();
        let bytes = encode(&signal);
        let eq =
            || Equalizer::from_preset(44_100, include_str!("../../../../../integrations/audio/noCUE-Dialogue.txt")).unwrap().into_stream();
        let mut reference = eq();
        reference.process(&mut signal);
        for limit in [1, 3, 5, 8, 19, 2047, 2048] {
            let mut output = vec![];
            let input = Fragments { input: &bytes, limit, interrupted: true };
            let counts = Format::F32le.filter(input, &mut output, eq()).unwrap();
            assert_eq!(counts, reference.counts());
            assert_eq!(output, encode(&signal));
        }
    }

    #[test]
    fn partial_final_frames_are_errors_and_are_never_padded_or_forwarded() {
        for (format, width) in [(Format::S16le, 4), (Format::F32le, 8)] {
            for extra in 1..width {
                let mut output = vec![];
                let err = format.filter(&[0; 16][..width + extra], &mut output, flat()).unwrap_err();
                assert_eq!(err.kind(), ErrorKind::InvalidData);
                assert_eq!(output.len(), width);
            }
            assert_eq!(format.filter(io::empty(), io::sink(), flat()).unwrap(), StreamCounts::default());
        }
    }

    // The host will not send another frame until it has received the first one.
    struct Host<'a>(&'a Cell<usize>);

    impl Read for Host<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            match self.0.get() {
                0 => {
                    self.0.set(1);
                    buf[..4].copy_from_slice(&[0, 1, 2, 3]);
                    Ok(4)
                }
                6 => Ok(0),
                _ => Err(ErrorKind::WouldBlock.into()),
            }
        }
    }

    impl Write for Host<'_> {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            assert_eq!(buf[0] as usize, self.0.get() - 1);
            self.0.set(self.0.get() + 1);
            Ok(1)
        }

        fn flush(&mut self) -> io::Result<()> {
            assert_eq!(self.0.get(), 5);
            self.0.set(6);
            Ok(())
        }
    }

    #[test]
    fn complete_frames_are_written_and_flushed_before_waiting_for_more_input() {
        let state = Cell::new(0);
        Format::S16le.filter(Host(&state), Host(&state), flat()).unwrap();
        assert_eq!(state.get(), 6);
    }

    #[test]
    fn output_errors_stop_the_stream() {
        let mut too_small = [0u8; 2];
        let err = Format::S16le.filter(&[0; 4][..], &mut too_small[..], flat()).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::WriteZero);
    }
}
