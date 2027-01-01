// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/lsh/lsh.go, setTimeWarp and write (GPL-3.0-or-later).
use super::*;

impl Call<'_> {
    /// Apply a live Time Warp table to the LINK hub. The caller selects capable channels
    /// from its current chain. Keep the reset and the table in one turn, and never touch stored file 6d64.
    pub fn link_time_warp(&mut self, data: &[u8]) -> DeviceResult<()> {
        let info = self.wire.info();
        if self.wire.address != Wrapping::Link(0)
            || (info.vendor_id, info.product_id) != (0x1b1c, 0x0c3f)
            || info.interface != Some(0)
            || !matches!((info.usage_page, info.usage), (0xff42, 1) | (0, 0))
            || (info.input_len, info.output_len) != (513, 513)
        {
            return Err(DeviceError::not_allowed("Time Warp requires an iCUE LINK System Hub."));
        }
        let invalid = || DeviceError::not_allowed("The Time Warp settings are invalid.");
        let (&count, body) = data.split_first().ok_or_else(invalid)?;
        let (rows, rest) = body.as_chunks::<4>();
        if !(1..=24).contains(&count) || usize::from(count) != rows.len() || !rest.is_empty() {
            return Err(invalid());
        }
        let mut last = 0;
        for &[channel, direction, speed, reserved] in rows {
            if channel <= last || channel > 24 || !matches!((direction, speed, reserved), (0, 0, 0) | (1..=3, 0..=2, 0)) {
                return Err(invalid());
            }
            last = channel;
        }
        let _turn = self.acquire()?;
        if !self.wire.route.software.load(Ordering::Acquire) {
            return Err(DeviceError::not_allowed("The LINK hub must be in software mode for Time Warp."));
        }
        self.write(File::passing(0x37, Some(0x35)), data)?;
        self.write_once(&[0x15, 1])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nocue_core::{device::DeviceMode, hid::HidSystem};
    use nocue_fakes::{Bragi, Fault as Failure, Format, Plug, World, info};
    use nocue_hid::SharedMutex;
    use std::sync::Arc;

    const TABLE: &[u8] = &[2, 1, 0, 0, 0, 24, 3, 2, 0];

    fn hub(pid: u16) -> (Plug<Bragi>, Wire, Limit) {
        let world = World::new();
        let mut fw = Bragi::new(Format::Link, 513);
        fw.main().allow_external_ports = true;
        let plug = world.plug(info(pid, "link", 513), fw);
        let mutex = SharedMutex::new(&format!(r"Local\bragi-time-warp-{}", std::process::id()));
        let wire = Wire::new(world.open(plug.info()).unwrap(), Wrapping::Link(0), Arc::new(mutex)).unwrap();
        (plug, wire, Limit::time_only(Duration::from_secs(2)))
    }

    #[test]
    fn writes_the_typed_table_then_resets_leds_once() {
        let (plug, wire, limit) = hub(0x0c3f);
        let mut call = wire.call(&limit);
        call.set_mode(DeviceMode::Software).unwrap();
        plug.clear();
        call.link_time_warp(TABLE).unwrap();
        let reports = plug.reports();
        assert_eq!(reports.len(), 5);
        assert!(reports[0].starts_with(&[0, 0, 1, 5, 1, 1, 0x37, 0]));
        assert!(reports[1].starts_with(&[0, 0, 1, 13, 1, 0x37, 0]));
        assert!(reports[2].starts_with(&[0, 0, 1, 6, 1, 11, 0, 0, 0, 0x35, 0]));
        assert_eq!(reports[3], reports[0]);
        assert!(reports[4].starts_with(&[0, 0, 1, 0x15, 1]));
        let mut fw = plug.firmware.lock().unwrap();
        let target = fw.main();
        assert_eq!(target.writes, [(0x37, [&[0x35, 0][..], TABLE].concat())]);
        assert_eq!((target.commits, target.kept_writes), (1, 0));
        assert_eq!(target.open_file(1), None);
    }

    #[test]
    fn refuses_wrong_mode_product_and_child_without_writing() {
        let (plug, wire, limit) = hub(0x0c3f);
        assert_eq!(wire.call(&limit).link_time_warp(TABLE).unwrap_err().fault, Fault::NotAllowed);
        assert!(plug.reports().is_empty());
        plug.firmware.lock().unwrap().target(1);
        let child = wire.at(Wrapping::Link(1)).unwrap();
        let (other, wrong, _) = hub(0x0c32);
        for (plug, wire) in [(plug, child), (other, wrong)] {
            let mut call = wire.call(&limit);
            call.set_mode(DeviceMode::Software).unwrap();
            plug.clear();
            assert_eq!(call.link_time_warp(TABLE).unwrap_err().fault, Fault::NotAllowed);
            assert!(plug.reports().is_empty());
        }
    }

    #[test]
    fn validates_the_entire_table_before_sending_anything() {
        let (plug, wire, limit) = hub(0x0c3f);
        let mut call = wire.call(&limit);
        call.set_mode(DeviceMode::Software).unwrap();
        plug.clear();
        let mut all = vec![25];
        for i in 1..=25 {
            all.extend([i, 1, 0, 0]);
        }
        for bad in [
            &[][..],
            &[0],
            &[1, 1, 1, 0],
            &[1, 1, 1, 0, 0, 0],
            &[2, 1, 1, 0, 0],
            &[1, 0, 1, 0, 0],
            &[1, 25, 1, 0, 0],
            &[1, 1, 0, 1, 0],
            &[1, 1, 4, 0, 0],
            &[1, 1, 1, 3, 0],
            &[1, 1, 2, 1, 1],
            &[2, 1, 0, 0, 0, 1, 1, 0, 0],
            &[2, 2, 1, 0, 0, 1, 1, 0, 0],
            &all,
        ] {
            assert_eq!(call.link_time_warp(bad).unwrap_err().fault, Fault::NotAllowed);
        }
        assert!(plug.reports().is_empty());
        all.truncate(1 + 24 * 4);
        all[0] = 24;
        call.link_time_warp(&all).unwrap();
    }

    #[test]
    fn failed_table_or_reset_never_replays_either_write() {
        for step in 1..=5 {
            let (plug, wire, limit) = hub(0x0c3f);
            let mut call = wire.call(&limit);
            call.set_mode(DeviceMode::Software).unwrap();
            plug.clear();
            if matches!(step, 3 | 5) {
                for _ in 1..step {
                    plug.fault(Failure::Pass);
                }
                plug.fault(Failure::Silent);
                assert_eq!(call.link_time_warp(TABLE).unwrap_err().fault, Fault::Timeout);
            } else {
                let mut fw = plug.firmware.lock().unwrap();
                fw.reject = Some(fw.commands + step);
                drop(fw);
                assert_eq!(call.link_time_warp(TABLE).unwrap_err().fault, Fault::BadReply);
            }
            let sent = plug.reports();
            assert_eq!(sent.iter().filter(|report| report[3] == 6).count(), usize::from(step >= 3));
            assert_eq!(sent.iter().filter(|report| report[3] == 0x15).count(), usize::from(step == 5));
        }
    }
}
