// SPDX-License-Identifier: GPL-3.0-or-later
use std::sync::Arc;

use nocue_core::{
    device::{CoolingDevice, DeviceMode, DeviceResult},
    hid::{HidInfo, HidSystem},
    limit::Limit,
};
use nocue_custody::{Coolers, Model, Safety, Seat, Situation, Voice};
use nocue_hid::{CORSAIR_MUTEX, SharedMutex};

use crate::{data, device::Commander, ports};
use nocue_bragi::{File, Wire, Wrapping};
use nocue_core::{device::DeviceError, hid::HidConnection};

// OpenLinkHub src/devices/cc/cc.go, ccxt/ccxt.go and cduo/cduo.go getDevices, getLedDevices,
// getDeviceData, setSpeed (GPL-3.0-or-later). All but 0C32 are untested.
// The XT's first LED record is the separate external header. Its first speed is a fan.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Layout {
    Pump,
    External,
    Dual,
}
#[derive(Clone, Copy)]
pub(super) struct Board {
    pub pid: u16,
    pub name: &'static str,
    pub size: usize,
    pub ports: usize,
    pub spinning: u8,
    pub layout: Layout,
}
pub(super) const BOARDS: [Board; 4] = [
    Board { pid: 0x0c32, name: "Commander Core cooler", size: 65, ports: 7, spinning: 7, layout: Layout::Pump },
    Board { pid: 0x0c1c, name: "Commander Core cooler", size: 97, ports: 7, spinning: 7, layout: Layout::Pump },
    Board { pid: 0x0c2a, name: "COMMANDER CORE XT", size: 385, ports: 6, spinning: 7, layout: Layout::External },
    Board { pid: 0x0c56, name: "COMMANDER DUO", size: 65, ports: 2, spinning: 3, layout: Layout::Dual },
];

impl Board {
    fn of(info: &HidInfo) -> Option<Self> {
        BOARDS.iter().copied().find(|b| b.pid == info.product_id)
    }
    pub fn has_coolant(self) -> bool {
        self.layout == Layout::Pump
    }
    fn accepts_size(self, size: usize) -> bool {
        // Firmware 1 on 0C1C uses 1024 bytes plus the report ID.
        size == self.size || (self.pid == 0x0c1c && size == 1025)
    }
    pub fn connected(self, status: u8) -> bool {
        status == self.spinning || (self.spinning == 7 && status == 2)
    }
}

/// Everything that speaks like a Commander Core.
pub struct CommanderCore {
    mutex: Arc<SharedMutex>,
}

pub type CommanderCores = Coolers<CommanderCore>;

/// All of them in this PC.
pub fn commander_cores(hid: Arc<dyn HidSystem>) -> CommanderCores {
    with_mutex(hid, CORSAIR_MUTEX)
}

pub(crate) fn with_mutex(hid: Arc<dyn HidSystem>, name: &str) -> CommanderCores {
    Coolers::new(CommanderCore { mutex: Arc::new(SharedMutex::new(name)) }, hid)
}

impl CommanderCore {
    fn wire(&self, voice: Voice) -> DeviceResult<Wire> {
        let board = Board::of(voice.info()).ok_or_else(|| DeviceError::not_allowed("Unsupported controller."))?;
        if !board.accepts_size(voice.info().input_len) || voice.info().output_len != voice.info().input_len {
            return Err(DeviceError::bad_reply("Unexpected Commander Core report size."));
        }
        Wire::new(Box::new(voice), Wrapping::V1(0), self.mutex.clone())
    }
}

impl Model for CommanderCore {
    fn name(&self) -> &str {
        "Commander Core"
    }

    fn is_cooler(&self, info: &HidInfo) -> bool {
        Board::of(info).is_some_and(|b| info.input_len == 0 || b.size == info.input_len || b.has_coolant())
            && info.interface == Some(0)
            && matches!((info.usage_page, info.usage), (0xff42, 1) | (0, 0))
    }

    fn describe(&self, info: &HidInfo) -> String {
        Board::of(info).map_or("Commander Core cooler", |b| b.name).into()
    }

    fn is_tested(&self, info: &HidInfo) -> bool {
        info.product_id == 0x0c32
    }

    fn prefix(&self) -> &str {
        "commander-core"
    }

    fn products(&self) -> Vec<u16> {
        BOARDS.iter().map(|board| board.pid).collect()
    }
    fn safety(&self) -> Safety {
        Safety::Asked
    }

    fn take(&self, voice: Voice, seat: Seat, situation: &Situation<'_>, limit: &Limit) -> DeviceResult<Arc<dyn CoolingDevice>> {
        let board = Board::of(situation.info).ok_or_else(|| DeviceError::not_allowed("Unsupported controller."))?;
        let wire = self.wire(voice)?;
        let mut call = wire.call(limit);
        // Whoever takes a cooler that does not answer cannot know how warm it is, nor whether it goes back.
        call.mode()?;
        seat.take();
        call.set_mode(DeviceMode::Software)?;
        let mut options = vec![];
        let channels = data::channels(&call.discover(File::PORTS)?, board, situation.options, &mut options)?;
        // Re-entry restores the last software settings. Make every known channel safe before
        // querying firmware, pump type, radiator size or LEDs.
        let full = channels.iter().map(|c| (c.index, 100)).collect();
        if !channels.is_empty() {
            call.passing(File::DUTIES, &data::duties(&channels, &full)?)?;
        }
        let lcd = situation.all.iter().any(|d| matches!(d.product_id, 0x0c39 | 0x0c33));
        let identity = data::identify(&mut call, situation, lcd, board)?;
        let layout = call.discover(File::LEDS).and_then(|records| {
            if board.has_coolant() {
                data::zones(&records)
            } else {
                ports::zones(&mut call, board, &records, situation.options, &mut options)
            }
        });
        let zones = data::optional(layout, "lighting")?.unwrap_or_default();
        limit.check()?;
        Ok(Arc::new(Commander::new(wire, seat, identity, channels, zones, board, options)))
    }

    fn release(&self, voice: &Voice, limit: &Limit, has_failed: bool, is_taken: &dyn Fn() -> bool) -> DeviceResult<bool> {
        self.wire(voice.clone())?.release(limit, has_failed, is_taken)
    }

    /// Reading and writing endpoints is what whoever controls a cooler does all the time. Its mode and its version are asked for by others as
    /// well, for example by a noCUE that tries to free it.
    fn is_sign_of_control(&self, info: &HidInfo, report: &[u8]) -> bool {
        Board::of(info).is_some_and(|b| b.accepts_size(report.len()))
            && (info.input_len == 0 || report.len() == info.input_len)
            && Wrapping::V1(0).is_control(report)
    }
}
