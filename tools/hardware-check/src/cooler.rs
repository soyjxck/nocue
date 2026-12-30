// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    process,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use nocue_cooler::{CommanderCores, commander_cores};
use nocue_core::{
    color::Rgb,
    device::{
        ChannelKind, CoolerRescue, CoolingDevice, CoolingReading, DeviceError, DeviceMode, DeviceResult, Duties, Family, Handback, LedZone,
        LightingDevice, Which,
    },
    hid::HidSystem,
    limit::{Limit, Stop},
    option::Options,
};

use crate::Report;

pub const RELEASE: Duration = Duration::from_secs(4);
/// The slowest that the fans ever run here. Enough for a processor under full load, and slow enough to tell it from full speed.
const SLOW: u8 = 80;

/// Asks again until it has worked or the time is over. A thread that gets stuck in Windows is left behind.
pub fn hand_back(connector: &CommanderCores, which: Which, time: Duration) -> Handback {
    let (tx, rx) = mpsc::channel();
    let connector = connector.clone();
    thread::spawn(move || {
        let start = Instant::now();
        loop {
            let result = connector.hand_back(which, &Limit::time_only(Duration::from_secs(1)));
            if matches!(result, Handback::Done { .. } | Handback::Controlled) || start.elapsed() >= time {
                let _ = tx.send(result);
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
    });
    rx.recv_timeout(time + Duration::from_secs(2)).unwrap_or(Handback::Failed)
}

/// Whatever happens inside `work`, the cooler ends up looking after itself.
pub fn guarded(
    hid: Arc<dyn HidSystem>,
    report: &mut Report,
    seconds: u64,
    work: impl FnOnce(&CommanderCores, &mut Report) -> Result<(), DeviceError>,
) {
    let connector = commander_cores(hid);
    let done = Arc::new(AtomicBool::new(false));
    let (watch, finished) = (connector.clone(), done.clone());
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(seconds));
        if !finished.load(Ordering::SeqCst) {
            say!("Time limit reached. Handing back: {:?}", hand_back(&watch, Which::All, RELEASE));
            process::exit(4);
        }
    });
    let outcome = catch_unwind(AssertUnwindSafe(|| work(&connector, report)));
    // Before a word is said about it.
    let start = Instant::now();
    let result = hand_back(&connector, Which::All, RELEASE * 3);
    done.store(true, Ordering::SeqCst);
    let took = start.elapsed().as_millis();
    match outcome {
        Ok(Ok(())) => {}
        Ok(Err(e)) => report.check("no errors", false, format_args!("{:?}: {e}", e.fault)),
        Err(_) => report.check("no panics", false, "see above"),
    }
    let released = matches!(result, Handback::Done { .. });
    report.check("handed back to its onboard mode", released, format_args!("{result:?} after {took} ms"));
    if !released {
        say!("COULD NOT CONFIRM ONBOARD MODE. Start iCUE or restart the PC.");
    }
}

/// Only frees a cooler that nobody controls. Listens first, so it can be called at any time. A cooler that was reset is there again within
/// a second or two, so it tries for a while.
pub fn release(hid: Arc<dyn HidSystem>, report: &mut Report) {
    let patience = Duration::from_secs(3);
    let result = hand_back(&commander_cores(hid), Which::Silent { patience, since: Instant::now() }, Duration::from_secs(20));
    let detail = match result {
        Handback::Done { rescued: true } => "it was in software mode and nobody talked to it, so it was handed back",
        Handback::Done { rescued: false } => "it is in onboard mode",
        Handback::Controlled => "a program that is running controls it",
        Handback::NoCooler => "there is none",
        Handback::Listening | Handback::Failed => "COULD NOT CONFIRM ONBOARD MODE. Start iCUE or restart the PC",
    };
    report.check("the cooler is looked after", !matches!(result, Handback::Listening | Handback::Failed), detail);
}

pub fn limit() -> Limit {
    Limit::time_only(Duration::from_secs(3))
}

fn duties(device: &dyn CoolingDevice, fans: u8) -> Duties {
    device.channels().iter().map(|c| (c.index, if c.kind == ChannelKind::Pump { 100 } else { fans })).collect()
}

/// Nothing here is worth a hot PC. Whatever is unusual ends the check, and the cooler goes back at once.
fn is_well(reading: &CoolingReading) -> Result<(), DeviceError> {
    // Under full load for hours it is close to that with iCUE as well.
    let coolant = reading.coolant.filter(|c| (10.0..50.0).contains(c));
    let pump = reading.channels.first().and_then(|c| c.rpm).filter(|rpm| *rpm > 500);
    match (coolant, pump) {
        (Some(_), Some(_)) => Ok(()),
        _ => Err(DeviceError::bad_reply(format!("The coolant is too warm, or the pump does not run as it should: {}", show(reading)))),
    }
}

fn show(r: &CoolingReading) -> String {
    let list = |f: &dyn Fn(usize) -> Option<u16>| {
        (0..r.channels.len()).map(|i| f(i).map_or("-".into(), |v| v.to_string())).collect::<Vec<_>>().join(" ")
    };
    format!(
        "water {:?}, probe {:?}, rpm [{}], duty [{}]",
        r.coolant,
        r.probe,
        list(&|i| r.channels[i].rpm),
        list(&|i| r.channels[i].duty.map(u16::from))
    )
}

/// The first one of a family that somebody has seen working. Nobody has agreed to anything else here.
pub fn first<T: ?Sized>(family: &dyn Family<T>, limit: &Limit) -> DeviceResult<Arc<T>> {
    let nothing = || DeviceError::lost(format!("Nothing found: {}.", family.name()));
    let found = family.find()?.into_iter().find(|found| found.is_tested).ok_or_else(nothing)?;
    family.open(&found.id, &Options::new(), limit)?.ok_or_else(nothing)
}

fn connect(connector: &CommanderCores) -> Result<Arc<dyn CoolingDevice>, DeviceError> {
    first(connector, &Limit::time_only(Duration::from_secs(8)))
}

pub fn check(hid: Arc<dyn HidSystem>, report: &mut Report) {
    let same = hid.clone();
    guarded(hid, report, 100, |connector, report| {
        let start = Instant::now();
        let result = hand_back(connector, Which::All, RELEASE);
        let ok = matches!(result, Handback::Done { .. });
        report.check("rescue before anything else", ok, format_args!("{result:?} after {} ms", start.elapsed().as_millis()));
        if !ok {
            return Err(DeviceError::lost("Nobody can be sure to get the cooler back, so nobody takes it."));
        }

        let start = Instant::now();
        let device = connect(connector)?;
        let id = device.identity();
        report.check(
            "connected",
            device.channels().len() == 7,
            format_args!("{} ms, {}, firmware {:?}", start.elapsed().as_millis(), id.name, id.firmware),
        );
        let lights = device.clone().lights();
        report.check(
            "lights",
            lights.as_ref().is_some_and(|l| l.led_count() == 72),
            format_args!("{:?} LEDs", lights.as_ref().map(|l| l.led_count())),
        );

        thread::sleep(Duration::from_secs(4));
        let start = Instant::now();
        let full = device.read(&limit())?;
        let took = start.elapsed().as_millis();
        let plausible = full.coolant.is_some_and(|c| c > 15.0 && c < 60.0)
            && full.channels.iter().all(|c| c.rpm.is_some_and(|r| r > 500) && c.duty == Some(100));
        report.check("readings at 100%", plausible, format_args!("{} ({took} ms)", show(&full)));
        is_well(&full)?;

        device.set_duties(&duties(&*device, SLOW), &limit())?;
        let back = device.read(&limit())?;
        report.check("slower fans read back at once", back.channels.iter().skip(1).all(|c| c.duty == Some(SLOW)), show(&back));
        is_well(&back)?;
        thread::sleep(Duration::from_secs(5));
        let slow = device.read(&limit())?;
        let slower = slow
            .channels
            .iter()
            .zip(&full.channels)
            .skip(1)
            .all(|(s, f)| s.rpm.zip(f.rpm).is_some_and(|(s, f)| u32::from(s) * 100 < u32::from(f) * 90));
        report.check(
            "fans slowed down, pump did not",
            slower && slow.channels[0].rpm > full.channels[0].rpm.map(|r| r / 10 * 9),
            show(&slow),
        );

        together(&device, report)?;

        device.set_duties(&duties(&*device, 100), &limit())?;
        let start = Instant::now();
        let result = hand_back(connector, Which::All, RELEASE);
        let took = start.elapsed().as_millis();
        let ok = result == Handback::Done { rescued: true } && device.mode(&limit())? == DeviceMode::Onboard;
        report.check("rescue beside an open handle", ok, format_args!("{result:?} after {took} ms"));
        report.check("no readings in onboard mode", device.read(&limit()).is_err(), "as documented");
        device.close();
        left_alone(connector, &commander_cores(same), report)
    });
}

/// Whether somebody looks after the cooler is found out by listening. That needs a cooler that says nothing unless it is asked, in both
/// modes, and replies that everybody can hear. `other` stands for another program.
fn left_alone(connector: &CommanderCores, other: &CommanderCores, report: &mut Report) -> Result<(), DeviceError> {
    let patience = Duration::from_secs(3);
    let listen = |expected| {
        let start = Instant::now();
        let result = hand_back(other, Which::Silent { patience, since: start }, RELEASE * 2);
        (result == expected, format!("{result:?} after {} ms", start.elapsed().as_millis()))
    };
    let (ok, detail) = listen(Handback::Done { rescued: false });
    report.check("nothing but silence in onboard mode", ok, detail);

    let device = connect(connector)?;
    let (stop, asking) = (Stop::new(), device.clone());
    let ended = stop.clone();
    let asker = thread::spawn(move || while !ended.wait(Duration::from_secs(1)) && asking.read(&limit()).is_ok() {});
    let (ok, detail) = listen(Handback::Controlled);
    let still = device.mode(&limit())? == DeviceMode::Software;
    stop.request();
    let _ = asker.join();
    report.check("a cooler that is controlled is left alone", ok && still, detail);

    // As if this program had been ended by force. Everything runs at 100% for as long as that takes.
    device.set_duties(&duties(&*device, 100), &limit())?;
    device.close();
    let (ok, detail) = listen(Handback::Done { rescued: true });
    report.check("a cooler that was left behind is found and freed", ok, detail);
    Ok(())
}

/// Lighting must not disturb cooling: dark frames at full rate while duties are written and read back.
fn together(device: &Arc<dyn CoolingDevice>, report: &mut Report) -> Result<(), DeviceError> {
    let Some(lights) = device.clone().lights() else { return Ok(()) };
    let stop = Stop::new();
    let ended = stop.clone();
    let painter = thread::spawn(move || {
        let frame = vec![Rgb::BLACK; lights.led_count()];
        let (mut frames, mut slowest) = (0u32, Duration::ZERO);
        while !ended.wait(Duration::from_millis(33)) {
            let start = Instant::now();
            lights.show(&frame, &Limit::new(Duration::from_millis(500), &ended))?;
            slowest = slowest.max(start.elapsed());
            frames += 1;
        }
        Ok::<_, DeviceError>((frames, slowest))
    });
    let (begin, mut passes, mut slowest, mut wrong) = (Instant::now(), 0u32, Duration::ZERO, 0u32);
    // Tachometers never stand still, so a controller that repeats itself for long has frozen. How long is long?
    let (mut before, mut since, mut still, mut news) = (None, begin, Duration::ZERO, 0u32);
    while begin.elapsed() < Duration::from_secs(8) {
        let want = SLOW + (passes % 10) as u8;
        let start = Instant::now();
        device.set_duties(&duties(&**device, want), &limit())?;
        let r = device.read(&limit())?;
        slowest = slowest.max(start.elapsed());
        is_well(&r)?;
        wrong += u32::from(r.coolant.is_none() || r.channels.iter().skip(1).any(|c| c.duty != Some(want)));
        passes += 1;
        let speeds: Vec<_> = r.channels.iter().map(|c| c.rpm).collect();
        if before.as_ref() != Some(&speeds) {
            (before, since, news) = (Some(speeds), Instant::now(), news + 1);
        }
        still = still.max(since.elapsed());
        thread::sleep(Duration::from_millis(40));
    }
    say!("     speeds changed {news} times in 8 s, and were the same for {} ms at most", still.as_millis());
    stop.request();
    let painted = painter.join().map_err(|_| DeviceError::lost("The lighting thread panicked."))?;
    let detail = match &painted {
        Ok((frames, worst)) => format!("{frames} frames, slowest {} ms", worst.as_millis()),
        Err(e) if e.fault == nocue_core::device::Fault::Stopped => "stopped in the middle of a frame".into(),
        Err(e) => format!("lighting failed: {e}"),
    };
    let lit = !detail.starts_with("lighting failed");
    report.check(
        "lighting and cooling together",
        lit && wrong == 0 && passes > 20 && slowest < Duration::from_millis(300),
        format_args!("{passes} cooling passes, slowest {} ms, {wrong} wrong; {detail}", slowest.as_millis()),
    );
    Ok(())
}

/// For eyes: every colour on fans and pump, then every one of them on its own.
pub fn lights(hid: Arc<dyn HidSystem>, report: &mut Report) {
    guarded(hid, report, 75, |connector, report| {
        let device = connect(connector)?;
        device.set_duties(&duties(&*device, 90), &limit())?;
        let Some(lights) = device.clone().lights() else { return Err(DeviceError::lost("No lights found.")) };
        colours(&*lights, &|| is_well(&device.read(&limit())?), report)
    });
}

/// The same for the memory. Nothing there can overheat, but whoever was ended for this may have left the cooler as it was.
pub fn memory(hid: Arc<dyn HidSystem>, report: &mut Report) {
    release(hid, report);
    if report.failures > 0 {
        return;
    }
    report.check("PawnIO is installed", nocue_board::memory_driver_installed(), "without it nobody gets at the memory");
    let result = match first(&nocue_board::MemoryConnector::new() as &dyn Family<dyn LightingDevice>, &limit()) {
        Ok(lights) => {
            let zones: Vec<_> = lights.zones().iter().map(|zone| format!("{} with {} LEDs", zone.name, zone.count)).collect();
            report.check("found", zones.len() == 2, format_args!("{}: {}", lights.identity().name, zones.join(", ")));
            let result = colours(&*lights, &|| Ok(()), report);
            lights.close();
            result
        }
        Err(e) => Err(e),
    };
    if let Err(e) = result {
        report.check("no errors", false, format_args!("{:?}: {e}", e.fault));
    }
}

fn colours(lights: &dyn LightingDevice, is_well: &dyn Fn() -> Result<(), DeviceError>, report: &mut Report) -> Result<(), DeviceError> {
    let zones = lights.zones();
    let hold = |what: &str, colour: &dyn Fn(&LedZone, usize) -> Rgb| {
        is_well()?;
        say!("     now showing: {what}");
        let frame: Vec<Rgb> = zones.iter().flat_map(|z| (0..z.count).map(move |i| (z, i))).map(|(z, i)| colour(z, i)).collect();
        for _ in 0..30 {
            lights.show(&frame, &limit())?;
            thread::sleep(Duration::from_millis(100));
        }
        Ok::<_, DeviceError>(())
    };
    hold("everything red", &|_, _| Rgb::new(255, 0, 0))?;
    hold("everything green", &|_, _| Rgb::new(0, 255, 0))?;
    hold("everything blue", &|_, _| Rgb::new(0, 0, 255))?;
    for zone in zones {
        hold(&format!("only {} white, its first LED red", zone.name), &|z, i| match (z.id == zone.id, i) {
            (false, _) => Rgb::BLACK,
            (true, 0) => Rgb::new(255, 0, 0),
            (true, _) => Rgb::new(90, 90, 90),
        })?;
    }
    hold("everything off", &|_, _| Rgb::BLACK)?;
    report.check("all patterns sent", true, "did they look right?");
    Ok(())
}
