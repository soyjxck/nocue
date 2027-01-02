// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use nocue_core::{
    device::DeviceResult,
    hid::{HidConnection, HidInfo},
};
use nocue_fakes::Firmware;
use std::{
    sync::{atomic::AtomicBool, mpsc},
    thread,
};

/// Unlike the virtual clock, a blocking HID read consumes the time it was given.
struct Waiting {
    inner: Box<dyn HidConnection>,
    waits: mpsc::Sender<Duration>,
}

impl HidConnection for Waiting {
    fn info(&self) -> &HidInfo {
        self.inner.info()
    }
    fn write(&self, report: &[u8], limit: &Limit) -> DeviceResult<()> {
        self.inner.write(report, limit)
    }
    fn read(&self, report: &mut [u8], limit: &Limit) -> DeviceResult<usize> {
        let result = self.inner.read(report, limit);
        if result.as_ref().is_err_and(|e| e.fault == Error::Timeout) {
            self.waits.send(limit.remaining()).unwrap();
            thread::sleep(limit.remaining());
        }
        result
    }
    fn set_feature(&self, report: &[u8], limit: &Limit) -> DeviceResult<()> {
        self.inner.set_feature(report, limit)
    }
    fn get_feature(&self, report: &mut [u8], limit: &Limit) -> DeviceResult<()> {
        self.inner.get_feature(report, limit)
    }
    fn discard_input(&self) -> DeviceResult<()> {
        self.inner.discard_input()
    }
    fn close(&self) {
        self.inner.close();
    }
}

fn waiting(world: &World, info: &HidInfo, shared: Arc<SharedMutex>) -> (Wire, mpsc::Receiver<Duration>) {
    let (waits, received) = mpsc::channel();
    let connection = Waiting { inner: world.open(info).unwrap(), waits };
    (Wire::new(Box::new(connection), Wrapping::V1(0), shared).unwrap(), received)
}

#[test]
fn one_lost_mode_reply_leaves_time_for_a_real_retry() {
    let world = World::new();
    let plug = world.plug(info(0x0c32, "mode", 65), Bragi::new(Format::V1, 65));
    let (wire, waits) = waiting(&world, plug.info(), mutex());
    plug.fault(Fault::Silent);
    assert_eq!(wire.call(&limit()).mode().unwrap(), DeviceMode::Onboard);
    assert_eq!(plug.reports(), [full(&[0, 8, 2, 3]), full(&[0, 8, 2, 3])]);
    assert!(waits.try_recv().unwrap() <= Duration::from_millis(115));
}

#[test]
fn a_silent_turn_yields_the_shared_lock_in_time_for_a_second_cooler() {
    let world = World::new();
    let shared = mutex();
    let silent = world.plug(info(0x0c32, "silent", 65), Bragi::new(Format::V1, 65));
    let (slow, waits) = waiting(&world, silent.info(), shared.clone());
    let healthy = world.plug(info(0x0c32, "healthy", 65), Bragi::new(Format::V1, 65));
    let fast = Wire::new(world.open(healthy.info()).unwrap(), Wrapping::V1(0), shared.clone()).unwrap();
    fast.call(&limit()).software(SoftwareMode::Normal).unwrap();
    silent.firmware.lock().unwrap().main().silent = true;
    thread::scope(|scope| {
        let worker = scope.spawn(|| slow.call(&limit()).firmware());
        waits.recv_timeout(Duration::from_secs(2)).unwrap();
        // Check acquisition itself, since Bragi rescue may proceed even if it could not get the lock.
        let held = shared.acquire(Duration::from_millis(300), &limit(), &AtomicBool::new(false)).unwrap();
        assert!(held.is_some());
        drop(held);
        assert_eq!(fast.call(&limit()).mode().unwrap(), DeviceMode::Software);
        fast.call(&limit()).passing(File::DUTIES, &[1, 1, 0, 100, 0]).unwrap();
        assert_eq!(worker.join().unwrap().unwrap_err().fault, Error::Timeout);
    });
    assert_eq!(silent.reports().len(), 2);
    assert_eq!(healthy.firmware.lock().unwrap().main().writes.len(), 1);
}

struct LostWrites {
    inner: Bragi,
    lose: usize,
}

impl Firmware for LostWrites {
    fn report(&mut self, packet: &[u8], now: Duration) -> Vec<Vec<u8>> {
        if packet.starts_with(&[0, 8, 1, 3, 0, 1]) && self.lose != 0 {
            self.lose -= 1;
            return vec![];
        }
        self.inner.report(packet, now)
    }
}

#[test]
fn last_job_retries_lost_writes_and_confirms_onboard_twice() {
    let world = World::new();
    let plug = world.plug(info(1, "headset", 65), LostWrites { inner: Bragi::new(Format::V1, 65), lose: 2 });
    let (wire, _waits) = waiting(&world, plug.info(), mutex());
    let shared = SharedDevice::new(wire, SoftwareMode::Normal);
    let job = shared.acquire(&limit()).unwrap();
    plug.clear();
    job.release(&Limit::time_only(Duration::from_millis(500))).unwrap();
    assert_eq!(plug.firmware.lock().unwrap().inner.main().mode, 1);
    let goodbye = full(&[0, 8, 1, 3, 0, 1]);
    let check = full(&[0, 8, 2, 3]);
    assert_eq!(plug.reports(), [goodbye.clone(), goodbye.clone(), goodbye, check.clone(), check]);
}

#[test]
fn a_transfer_of_control_cancels_drop_and_explicit_handback_without_leaking_a_user() {
    for explicit in [false, true] {
        let (_, plug, wire) = setup(Format::V1, Wrapping::V1(0));
        let shared = SharedDevice::new(wire, SoftwareMode::Normal);
        let stop = Stop::new();
        let budget = Limit::new(Duration::from_secs(1), &stop);
        let job = shared.acquire(&budget).unwrap();
        plug.clear();
        stop.yield_control();
        if explicit {
            assert_eq!(job.release(&budget).unwrap_err().fault, Error::Stopped);
        } else {
            drop(job);
        }
        assert!(plug.reports().is_empty());
        let next = shared.acquire(&limit()).unwrap();
        assert_eq!(plug.reports()[0], full(&[0, 8, 1, 3, 0, 2]));
        drop(next);
        assert_eq!(plug.firmware.lock().unwrap().main().mode, 1);
    }
}

#[test]
fn failed_last_release_has_a_finite_budget_and_no_phantom_user() {
    let (_, plug, wire) = setup(Format::V1, Wrapping::V1(0));
    let shared = SharedDevice::new(wire, SoftwareMode::Normal);
    let job = shared.acquire(&limit()).unwrap();
    plug.clear();
    plug.firmware.lock().unwrap().main().refuse_mode = true;
    assert_eq!(job.release(&limit()).unwrap_err().fault, Error::BadReply);
    assert_eq!(plug.reports().iter().filter(|p| p[2] == 1).count(), 3);
    plug.firmware.lock().unwrap().main().refuse_mode = false;
    plug.clear();
    let next = shared.acquire(&limit()).unwrap();
    assert_eq!(plug.reports()[0], full(&[0, 8, 1, 3, 0, 2]));
    plug.clear();
    plug.fault(Fault::Unplug);
    assert!(next.release(&limit()).unwrap_err().is_lost());
    assert_eq!(plug.reports().len(), 1);
}
