// SPDX-License-Identifier: GPL-3.0-or-later
// Linux drivers/hwmon/dme1737.c (GPL-2.0-or-later), platform device names, sysfs attributes and zone assignments.
//! Only the already bound SCH311x platform driver. No probing, SMBus, port I/O or driver configuration.
use super::{Channel, Error, Feedback, Profile, boost, request, sample};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
    str::FromStr,
    thread,
    time::Duration,
};

#[derive(Debug, PartialEq, Eq)]
struct Selection {
    device: u16,
    channel: u8,
    boost: Option<(u8, u16)>,
}

fn decimal<T: FromStr + ToString>(field: &str) -> Option<T> {
    let value = field.parse::<T>().ok()?;
    (value.to_string() == field).then_some(value)
}

fn parse(args: &[String]) -> Result<Selection, Error> {
    let (id, pwm, boost) = match args {
        [action, id, pwm] if action == "inspect" => (id, pwm, None),
        // The driver exposes 255 as a constant. SCH311x can have a lower firmware maximum (Microchip DS00001872A, p. 165).
        [action, id, pwm, percent, seconds, consent, ceiling]
            if action == "boost" && consent == "--supplemental-case-fan" && ceiling == "--verified-full-speed-curve" =>
        {
            let percent = decimal(percent).ok_or(Error::Range)?;
            let seconds = decimal(seconds).ok_or(Error::Range)?;
            request(percent, seconds)?;
            (id, pwm, Some((percent, seconds)))
        }
        _ => return Err(Error::Unsupported),
    };
    let device = id.strip_prefix("dme1737.").and_then(decimal).filter(|&n| n > 0).ok_or(Error::Unsupported)?;
    let channel = pwm.strip_prefix("pwm").and_then(decimal).filter(|n| (1..=3).contains(n)).ok_or(Error::Unsupported)?;
    Ok(Selection { device, channel, boost })
}

fn line(input: impl Read) -> Result<String, Error> {
    let mut text = String::new();
    input.take(32).read_to_string(&mut text).map_err(|_| Error::Access)?;
    if text.len() >= 32 || text.pop() != Some('\n') || text.is_empty() || text.contains(['\r', '\n', '\0']) {
        return Err(Error::Access);
    }
    Ok(text)
}

fn field(file: &Path) -> Result<String, Error> {
    line(File::open(file).map_err(|_| Error::Access)?)
}

fn identify(path: &Path) -> Result<(), Error> {
    let device = fs::canonicalize(path).map_err(|_| Error::Access)?;
    let driver = fs::canonicalize(path.join("driver")).map_err(|_| Error::Access)?;
    if device != path || !supported(&driver, &field(&path.join("name"))?) {
        return Err(Error::Unsupported);
    }
    Ok(())
}

fn supported(driver: &Path, name: &str) -> bool {
    driver == Path::new("/sys/bus/platform/drivers/dme1737") && name == "sch311x"
}

struct Header {
    path: PathBuf,
    channel: u8,
    // Keep the original sysfs file open. A removed and re-enumerated device must never receive a saved value.
    point: File,
}

impl Header {
    fn open(selection: &Selection) -> Result<Self, Error> {
        if !cfg!(target_os = "linux") {
            return Err(Error::Unsupported);
        }
        let path = PathBuf::from(format!("/sys/devices/platform/dme1737.{}", selection.device));
        identify(&path)?;
        let channel = selection.channel;
        let writing = selection.boost.is_some();
        let point = File::options()
            .read(true)
            .write(writing)
            .open(path.join(format!("pwm{channel}_auto_point1_pwm")))
            .map_err(|_| Error::Access)?;
        if writing {
            if point.metadata().map_err(|_| Error::Access)?.permissions().readonly() {
                return Err(Error::Access);
            }
            point.try_lock().map_err(|_| Error::Access)?;
        }
        Ok(Self { path, channel, point })
    }
}

fn write_point(point: &mut (impl Seek + Write), value: u8) -> io::Result<()> {
    point.rewind()?;
    let line = format!("{value}\n");
    // sysfs parses each write as a whole value. Never retry a suffix as a second, different command.
    if point.write(line.as_bytes())? != line.len() {
        return Err(io::ErrorKind::WriteZero.into());
    }
    Ok(())
}

fn profile(channel: u8, point: &mut (impl Seek + Read), read: impl Fn(&str) -> Result<String, Error>) -> Result<Profile, Error> {
    let attr = |suffix: &str| read(&format!("pwm{channel}_{suffix}"));
    point.rewind().map_err(|_| Error::Access)?;
    Ok(Profile {
        mode: decimal(&attr("enable")?).ok_or(Error::Access)?,
        zones: decimal(&attr("auto_channels_zone")?).ok_or(Error::Access)?,
        ramp_ms: decimal(&attr("ramp_rate")?).ok_or(Error::Access)?,
        low: decimal(&line(point)?).ok_or(Error::Access)?,
        minimum: decimal(&attr("auto_pwm_min")?).ok_or(Error::Access)?,
        high: decimal(&attr("auto_point2_pwm")?).ok_or(Error::Access)?,
    })
}

impl Channel for Header {
    fn profile(&mut self) -> Result<Profile, Error> {
        identify(&self.path)?;
        profile(self.channel, &mut self.point, |name| field(&self.path.join(name)))
    }

    fn feedback(&mut self, zones: u8) -> Result<Feedback, Error> {
        feedback(self.channel, zones, |name| decimal(&field(&self.path.join(name))?).ok_or(Error::Access))
    }

    fn write_low(&mut self, value: u8) -> Result<(), Error> {
        write_point(&mut self.point, value).map_err(|_| Error::Access)
    }

    fn wait(&mut self, duration: Duration) {
        thread::sleep(duration);
    }
}

fn feedback(channel: u8, zones: u8, read: impl Fn(&str) -> Result<i32, Error>) -> Result<Feedback, Error> {
    let duty = read(&format!("pwm{channel}"))?.try_into().map_err(|_| Error::Feedback)?;
    if read(&format!("fan{channel}_alarm"))? != 0 {
        return Err(Error::Feedback);
    }
    for (number, bit) in [(1, 1), (2, 2), (3, 4)] {
        if zones & bit == 0 {
            continue;
        }
        let temp = match read(&format!("zone{number}_auto_channels_temp"))? {
            1 => 1,
            2 => 2,
            4 => 3,
            _ => return Err(Error::Feedback),
        };
        let low = read(&format!("zone{number}_auto_point1_temp"))?;
        let full = read(&format!("zone{number}_auto_point2_temp"))?;
        let critical = read(&format!("zone{number}_auto_point3_temp"))?;
        let current = read(&format!("temp{temp}_input"))?;
        if !(0 < low && low < full && full <= critical && critical <= 125_000 && 0 < current && current < critical)
            || (current >= full && duty != 255)
            || read(&format!("temp{temp}_fault"))? != 0
            || read(&format!("temp{temp}_alarm"))? != 0
        {
            return Err(Error::Feedback);
        }
    }
    Ok(Feedback { duty, rpm: read(&format!("fan{channel}_input"))?.try_into().map_err(|_| Error::Feedback)? })
}

pub(crate) fn run(args: &[String]) -> Result<String, Error> {
    let selection = parse(args)?;
    let mut header = Header::open(&selection)?;
    let label = format!("sch311x dme1737.{} pwm{}", selection.device, selection.channel);
    if let Some((percent, seconds)) = selection.boost {
        let report = boost(&mut header, percent, seconds)?;
        Ok(format!(
            "{label} automatic, original {}, requested {}, confirmed {}, live duty {}, {} RPM, restored {} (raw PWM out of 255).",
            report.original.low, report.requested, report.applied.low, report.output.duty, report.output.rpm, report.restored.low
        ))
    } else {
        let profile = header.profile()?;
        profile.check()?;
        let output = sample(&mut header, profile)?;
        Ok(format!(
            "{label} automatic, zone mask {}, minimum {}/255, live duty {}/255, {} RPM.",
            profile.zones, profile.low, output.duty, output.rpm
        ))
    }
}

#[cfg(test)]
mod tests;
