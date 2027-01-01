// SPDX-License-Identifier: GPL-3.0-or-later
//! Hears whether another program is talking to the cooler. Windows gives a copy of every reply to everybody who has the device open, so
//! this only opens it and reads. It never sends anything.
use std::{
    collections::BTreeMap,
    thread,
    time::{Duration, Instant},
};

use nocue_core::{
    device::{DeviceError, Fault},
    hid::{HidInfo, HidSystem},
    limit::Limit,
};

use crate::Report;

fn coolers(hid: &dyn HidSystem) -> Result<Vec<HidInfo>, DeviceError> {
    let is_cooler = |d: &HidInfo| matches!(d.product_id, 0x0c32 | 0x0c1c) && d.interface == Some(0);
    Ok(hid.enumerate(0x1b1c)?.into_iter().filter(is_cooler).collect())
}

#[derive(Default)]
struct Heard {
    /// By the command that was answered, which is the third byte of a reply.
    replies: BTreeMap<[u8; 3], u32>,
    first: Option<Duration>,
    silence: Duration,
    /// What the cooler has told the other program: speeds, duties and temperatures.
    news: BTreeMap<u16, Vec<u8>>,
}

/// In the words of docs/COMMANDER-CORE.md. Whoever asked for it takes it apart in the same way.
fn explain(kind: u16, data: &[u8]) -> Option<String> {
    let (&count, data) = data.split_first()?;
    let count = usize::from(count);
    let number = |bytes: &[u8; 2]| i16::from_le_bytes(*bytes);
    Some(match kind {
        0x06 => format!("speeds {:?} rpm, the pump first", data.as_chunks::<2>().0.iter().take(count).map(number).collect::<Vec<_>>()),
        0x07 => format!("duties {:?} %", data.as_chunks::<4>().0.iter().take(count).map(|c| (c[0], c[2])).collect::<Vec<_>>()),
        0x10 => {
            let degrees = |c: &[u8; 3]| (c[0] == 0).then(|| f32::from(number(&[c[1], c[2]])) / 10.);
            format!("water and probe {:?} °C", data.as_chunks::<3>().0.iter().take(count).map(degrees).collect::<Vec<_>>())
        }
        _ => return None,
    })
}

/// Until the time is over, or until somebody was heard if that is `enough`.
fn listen(hid: &dyn HidSystem, cooler: &HidInfo, time: Duration, enough: bool) -> Result<Heard, DeviceError> {
    let handle = hid.open(cooler)?;
    let limit = Limit::time_only(time);
    let (start, mut last) = (Instant::now(), Instant::now());
    let (mut heard, mut input) = (Heard::default(), vec![0; cooler.input_len]);
    let result = loop {
        match handle.read(&mut input, &limit) {
            Ok(_) => {
                heard.first.get_or_insert(start.elapsed());
                heard.silence = heard.silence.max(last.elapsed());
                last = Instant::now();
                *heard.replies.entry([input[0], input[1], input[2]]).or_default() += 1;
                if input[..4] == [0, 0, 8, 0] {
                    heard.news.insert(u16::from_le_bytes([input[4], input[5]]), input[6..].to_vec());
                }
                if enough {
                    break Ok(());
                }
            }
            Err(_) if limit.check().is_err() => break Ok(()),
            // A moment too early.
            Err(e) if e.fault == Fault::Timeout => thread::sleep(Duration::from_millis(1)),
            Err(e) => break Err(e),
        }
    };
    handle.close();
    heard.silence = heard.silence.max(last.elapsed());
    result.map(|()| heard)
}

/// Whether anybody talks to any cooler. iCUE and noCUE both ask it something every second. An error if one of them cannot be listened to.
#[cfg(windows)]
pub fn anybody(hid: &dyn HidSystem) -> Result<bool, DeviceError> {
    for cooler in coolers(hid)? {
        if !listen(hid, &cooler, Duration::from_millis(2500), true)?.replies.is_empty() {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn check(hid: &dyn HidSystem, seconds: u64, report: &mut Report) {
    let found = coolers(hid).unwrap_or_default();
    report.check("a cooler is there", !found.is_empty(), found.len());
    for cooler in found {
        match listen(hid, &cooler, Duration::from_secs(seconds), false) {
            Ok(Heard { replies, first, silence, news }) => {
                let total: u32 = replies.values().sum();
                say!("     heard {total} replies in {seconds} s, the first after {first:.1?}, longest silence {silence:.1?}");
                for (head, count) in replies {
                    say!("       {head:02x?} x {count}");
                }
                for text in news.iter().filter_map(|(kind, data)| explain(*kind, data)) {
                    say!("     {text}");
                }
                report.check("listened to the end", true, "sent nothing");
            }
            Err(e) => report.check("listened to the end", false, e),
        }
    }
}
