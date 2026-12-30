// SPDX-License-Identifier: GPL-3.0-or-later
use std::sync::Arc;

use nocue_core::{
    device::DeviceResult,
    hid::{HidConnection, HidInfo},
    limit::Limit,
};

use crate::ledger::Ledger;

/// The only way to talk to a cooler. Whenever something is said the ledger hears about it, so that nobody takes the answer for one to another
/// program. All clones are one connection, and it is closed at the latest when the last of them is gone. A driver that gives up while it takes
/// a cooler over just lets go of its clone: the way back is still needed.
#[derive(Clone)]
pub struct Voice(Arc<Line>);

struct Line {
    hid: Box<dyn HidConnection>,
    ledger: Arc<Ledger>,
    key: usize,
}

impl Voice {
    pub(crate) fn new(hid: Box<dyn HidConnection>, ledger: Arc<Ledger>, key: usize) -> Self {
        Self(Arc::new(Line { hid, ledger, key }))
    }

    /// Right before something is sent.
    fn speak(&self) -> &dyn HidConnection {
        self.0.ledger.speak(self.0.key);
        &*self.0.hid
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        self.hid.close();
    }
}

impl HidConnection for Voice {
    fn info(&self) -> &HidInfo {
        self.0.hid.info()
    }
    fn write(&self, report: &[u8], limit: &Limit) -> DeviceResult<()> {
        self.speak().write(report, limit)
    }
    fn read(&self, report: &mut [u8], limit: &Limit) -> DeviceResult<usize> {
        self.0.hid.read(report, limit)
    }
    fn set_feature(&self, report: &[u8], limit: &Limit) -> DeviceResult<()> {
        self.speak().set_feature(report, limit)
    }
    fn get_feature(&self, report: &mut [u8], limit: &Limit) -> DeviceResult<()> {
        self.speak().get_feature(report, limit)
    }
    fn discard_input(&self) -> DeviceResult<()> {
        self.0.hid.discard_input()
    }
    fn close(&self) {
        self.0.hid.close();
    }
}
