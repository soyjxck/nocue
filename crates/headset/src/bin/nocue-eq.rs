// SPDX-License-Identifier: GPL-3.0-or-later
//! Stereo WAVE and streaming PCM filter. There is no device or service dependency.
#![forbid(unsafe_code)]
mod pcm;

use nocue_headset::equalizer::{Equalizer, MAX_PRESET_BYTES, SAMPLE_RATES};
use std::{
    env,
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, BufReader, BufWriter, IsTerminal, Read, Seek, SeekFrom, Write},
    process::ExitCode,
};

const FORMAT: &str = "Choose a stereo 16-bit PCM WAV file between 44100 and 192000 Hz.";
const HELP: &str = "Usage: nocue-eq PRESET.txt INPUT.wav OUTPUT.wav\n\
                    Or:    nocue-eq --stream PRESET.txt s16le|f32le RATE\n\
                    Use a noCUE preset with Keep channel layout. Choose a new WAV filename or\n\
                    pipe raw stereo PCM through stdin and stdout at 44100 to 192000 Hz.";

fn invalid(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason.to_owned())
}

fn bytes<const N: usize>(input: &mut impl Read) -> io::Result<[u8; N]> {
    let mut data = [0; N];
    input.read_exact(&mut data)?;
    Ok(data)
}

struct Wave {
    rate: u32,
    length: u32,
}

impl Wave {
    // Leave the reader at the first stereo frame. Validate even the skipped chunks
    // against both the RIFF boundary and the real file before creating any output.
    fn read(input: &mut (impl Read + Seek)) -> io::Result<Self> {
        let size = input.seek(SeekFrom::End(0))?;
        input.rewind()?;
        if bytes::<4>(input)? != *b"RIFF" || u64::from(u32::from_le_bytes(bytes(input)?)) + 8 != size || bytes::<4>(input)? != *b"WAVE" {
            return Err(invalid(FORMAT));
        }
        let mut rate = None;
        for _ in 0..1024 {
            let tag = bytes::<4>(input)?;
            let length = u32::from_le_bytes(bytes(input)?);
            let end = input.stream_position()? + u64::from(length) + u64::from(length % 2);
            if end > size {
                return Err(invalid(FORMAT));
            }
            match &tag {
                b"fmt " => {
                    if rate.is_some() || length < 16 || bytes::<4>(input)? != [1, 0, 2, 0] {
                        return Err(invalid(FORMAT));
                    }
                    let hz = u32::from_le_bytes(bytes(input)?);
                    if !SAMPLE_RATES.contains(&hz) || u32::from_le_bytes(bytes(input)?) != hz * 4 || bytes::<4>(input)? != [4, 0, 16, 0] {
                        return Err(invalid(FORMAT));
                    }
                    rate = Some(hz);
                }
                b"data" => {
                    if length == 0 || !length.is_multiple_of(4) || length > u32::MAX - 36 {
                        return Err(invalid(FORMAT));
                    }
                    return Ok(Self { rate: rate.ok_or_else(|| invalid(FORMAT))?, length });
                }
                _ => {}
            }
            input.seek(SeekFrom::Start(end))?;
        }
        Err(invalid(FORMAT))
    }

    fn filter(&self, mut input: impl Read, mut output: impl Write, mut eq: Equalizer) -> io::Result<usize> {
        output.write_all(b"RIFF")?;
        output.write_all(&(self.length + 36).to_le_bytes())?;
        output.write_all(b"WAVEfmt \x10\0\0\0\x01\0\x02\0")?;
        output.write_all(&self.rate.to_le_bytes())?;
        output.write_all(&(self.rate * 4).to_le_bytes())?;
        output.write_all(b"\x04\0\x10\0data")?;
        output.write_all(&self.length.to_le_bytes())?;

        let mut reader = input.by_ref().take(u64::from(self.length));
        let mut frames = [[0.0; 2]; 1024];
        let mut clipped = 0;
        while reader.limit() > 0 {
            let count = (reader.limit() / 4).min(frames.len() as u64) as usize;
            let block = &mut frames[..count];
            for channel in block.iter_mut().flatten() {
                *channel = f32::from(i16::from_le_bytes(bytes(&mut reader)?)) / 32768.0;
            }
            clipped += eq.process(block);
            for &value in block.iter().flatten() {
                output.write_all(&((value * 32768.0).round() as i16).to_le_bytes())?;
            }
        }
        output.flush()?;
        Ok(clipped)
    }
}

fn load(preset: &OsStr, rate: u32) -> io::Result<Equalizer> {
    let mut settings = String::new();
    File::open(preset)?.take(MAX_PRESET_BYTES as u64 + 1).read_to_string(&mut settings)?;
    Equalizer::from_preset(rate, &settings).map_err(invalid)
}

fn stream_args(args: &[OsString]) -> io::Result<(&OsStr, pcm::Format, u32)> {
    let [preset, format, rate] = args else { return Err(invalid(HELP)) };
    let format = match format.to_str() {
        Some("s16le") => pcm::Format::S16le,
        Some("f32le") => pcm::Format::F32le,
        _ => return Err(invalid("Use s16le or f32le stereo PCM.")),
    };
    let rate = rate
        .to_str()
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|hz| SAMPLE_RATES.contains(hz))
        .ok_or_else(|| invalid("Use a sample rate from 44100 to 192000 Hz."))?;
    Ok((preset, format, rate))
}

fn run(args: &[OsString]) -> io::Result<()> {
    if let [flag] = args
        && (flag == "--help" || flag == "-h")
    {
        let _ = writeln!(io::stderr(), "{HELP}");
        return Ok(());
    }
    if let [flag, rest @ ..] = args
        && flag == "--stream"
    {
        let (preset, format, rate) = stream_args(rest)?;
        let (input, output) = (io::stdin(), io::stdout());
        if input.is_terminal() || output.is_terminal() {
            return Err(invalid("Redirect both stdin and stdout. A terminal cannot carry binary PCM."));
        }
        let eq = load(preset, rate)?.into_stream();
        let counts = format.filter(input.lock(), output.lock(), eq)?;
        if counts.nonfinite_samples != 0 || counts.clamped_samples != 0 {
            let _ = writeln!(
                io::stderr(),
                "Silenced {} invalid samples and clamped {} input samples. Check the source format and level.",
                counts.nonfinite_samples,
                counts.clamped_samples
            );
        }
        if counts.peak_frames != 0 {
            let _ = writeln!(
                io::stderr(),
                "{} frames exceeded full scale. Increase Extra gain reduction and export again.",
                counts.peak_frames
            );
        }
        return Ok(());
    }
    let [preset, source, destination] = args else { return Err(invalid(HELP)) };
    let mut input = BufReader::new(File::open(source)?);
    let wave = Wave::read(&mut input)?;
    let eq = load(preset, wave.rate)?;
    let output = BufWriter::new(File::create_new(destination)?);
    let count = wave.filter(input, output, eq)?;
    if count != 0 {
        let _ = writeln!(io::stderr(), "{count} samples clipped. Increase Extra gain reduction and export again.");
    }
    Ok(())
}

fn main() -> ExitCode {
    match run(&env::args_os().skip(1).collect::<Vec<_>>()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let _ = writeln!(io::stderr(), "Could not filter audio. {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn stream_requires_a_known_stereo_format_and_supported_rate() {
        for (name, format) in [("s16le", pcm::Format::S16le), ("f32le", pcm::Format::F32le)] {
            for rate in [44100, 48000, 192000] {
                let args = ["My EQ.txt".into(), name.into(), rate.to_string().into()];
                assert_eq!(stream_args(&args).unwrap(), (OsStr::new("My EQ.txt"), format, rate));
            }
        }
        for invalid in ["", "s16le", "s24le 48000", "f32le 44099", "f32le 192001", "s16le 48k", "s16le 48000 mono"] {
            let args: Vec<_> = std::iter::once("EQ.txt").chain(invalid.split_whitespace()).map(OsString::from).collect();
            assert!(stream_args(&args).is_err());
        }
        assert!(run(&["--stream".into(), "EQ.txt".into(), "s16le".into()]).is_err());
    }

    fn wave() -> Vec<u8> {
        let mut input = Vec::new();
        for n in 0..1031_i16 {
            input.extend_from_slice(&n.to_le_bytes());
            input.extend_from_slice(&(-n).to_le_bytes());
        }
        let mut out = vec![];
        let original = Wave { rate: 48000, length: input.len() as u32 };
        let eq = Equalizer::new(48000, [0.; 10], 0.).unwrap();
        assert_eq!(original.filter(&input[..], &mut out, eq).unwrap(), 0);
        assert_eq!(out[44..], input);
        out
    }

    #[test]
    fn skips_padded_metadata_and_applies_a_bundled_profile_across_blocks() {
        let original = wave();
        let mut tagged = original.clone();
        tagged.splice(12..12, *b"JUNK\x01\0\0\0X\0");
        let length = tagged.len() as u32 - 8;
        tagged[4..8].copy_from_slice(&length.to_le_bytes());
        let mut file = Cursor::new(tagged);
        let header = Wave::read(&mut file).unwrap();
        let mut out = vec![];
        let eq = Equalizer::from_preset(header.rate, include_str!("../../../../integrations/audio/noCUE-Dialogue.txt")).unwrap();
        assert_eq!(header.filter(&mut file, &mut out, eq).unwrap(), 0);
        assert_eq!(out.len(), original.len());
        assert_eq!(out[..44], original[..44]);
        assert_ne!(out[44..], original[44..]);
        for &[l0, l1, r0, r1] in out[44..].as_chunks::<4>().0 {
            assert_eq!(i16::from_le_bytes([l0, l1]), -i16::from_le_bytes([r0, r1]));
        }
    }

    #[test]
    fn malformed_riff_never_becomes_a_new_recording() {
        let valid = wave();
        for (at, value) in [(0, 0), (4, 0), (8, 0), (16, 15), (20, 3), (22, 1), (26, 80), (28, 255), (34, 24), (40, 1), (43, 255)] {
            let mut data = valid.clone();
            data[at] = value;
            assert!(Wave::read(&mut Cursor::new(data)).is_err(), "offset {at}");
        }
        for end in [0, 11, 39, 44, valid.len() - 1] {
            assert!(Wave::read(&mut Cursor::new(&valid[..end])).is_err());
        }
    }
}
