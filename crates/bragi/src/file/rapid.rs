// SPDX-License-Identifier: GPL-3.0-or-later
// Wire facts only from iCUE capture notes in Delido/signalrgb-plugins Corsair_Bragi_Device.js
// (rapidtrigger_main_enable, main_disable, sensitivity_1.0mm and the 1 mm Game Mode pair). No code ported.
// Corsair_Bragi_Device.md, Init sequence and Confirmed during plugin bring-up: channel 0 assigns the data sessions.
//! VANGUARD 96 PRO has a separate Game Mode record. Never manufacture a record or infer a reset from a formula.
use super::*;
use std::hash::{BuildHasher, Hasher, RandomState};

impl File {
    pub(super) const RAPID: Self =
        Self { id: 0x48, handle: Handle::Two, kind: Some(0x63), class: Some(WriteClass::Kept), data_length_only: false };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RapidTrigger {
    pub enabled: bool,
    pub press: u8,
    pub release: u8,
    pub can_toggle: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RapidEdit {
    Enable(bool),
    Press(u8),
    Release(u8),
}

fn invalid() -> DeviceError {
    DeviceError::bad_reply("The keyboard did not confirm its Game Mode settings.")
}

fn parse(data: &[u8]) -> DeviceResult<RapidTrigger> {
    // No secondary actuation or custom reset in the captured records. The two primary distances agree.
    let &[1, point, 0, reset, 0, 37, 0, 34, flag @ 0..=1, duplicate, press @ 1..=10, release @ 1..=10] = data else {
        return Err(invalid());
    };
    if point != duplicate || !matches!((point, flag, reset), (10, 0, 19) | (10, 1, 9) | (20, 1, 19)) {
        return Err(invalid());
    }
    Ok(RapidTrigger { enabled: flag == 1, press, release, can_toggle: point == 10 })
}

impl Call<'_> {
    fn game_login(&self) -> DeviceResult<u8> {
        let [a, b, c, d, ..] = RandomState::new().build_hasher().finish().to_le_bytes();
        let nonce = [a, b, c, d];
        let reply = self.login_once(nonce)?;
        match reply.strip_prefix(&nonce) {
            Some([id @ (1 | 2), 0, ..]) => Ok(*id),
            _ => Err(invalid()),
        }
    }

    /// This endpoint uses connection 2, even though OpenLinkHub uses connection 0 for normal input and lighting.
    fn game_wire(&self) -> DeviceResult<Option<Wire>> {
        let info = self.wire.info();
        // The VANGUARD facts list interface 2. Retain the interface 1 layout with the same collection checks.
        if (info.vendor_id, info.product_id, info.input_len, info.output_len) != (0x1b1c, 0x2b0e, 1025, 1025)
            || !matches!((info.usage_page, info.usage, info.interface), (0xff42, 1, Some(1 | 2)))
            || self.wire.address != (Wrapping::Session { target: 0, session: 0 })
            || !self.wire.route.software.load(Ordering::Acquire)
        {
            return Ok(None);
        }
        // The capture opens 1 then 2 on channel 0. Never use an unconfirmed channel, or allocate
        // another session after an ambiguous result. Mode changes invalidate the previous setup.
        let generation = self.wire.route.generation.load(Ordering::Acquire);
        let mut setup = self.wire.route.rapid.try_lock().map_err(|_| invalid())?;
        if let Some((epoch, ready)) = *setup
            && epoch == generation
        {
            if !ready {
                return Ok(None);
            }
        } else {
            *setup = Some((generation, false));
            let first = self.game_login()?;
            let assigned = if first == 1 { self.game_login()? } else { first };
            if assigned != 2 {
                return Err(invalid());
            }
            *setup = Some((generation, true));
        }
        let mut wire = self.wire.clone();
        wire.address = Wrapping::Session { target: 0, session: 2 };
        Ok(Some(wire))
    }

    pub fn rapid_trigger(&mut self) -> DeviceResult<Option<RapidTrigger>> {
        let _turn = self.acquire()?;
        let Some(wire) = self.game_wire()? else { return Ok(None) };
        let call = wire.call(&self.limit);
        if call.command(&[2, 0xe1, 0])?.first() != Some(&1) {
            return Ok(None);
        }
        parse(&call.exact_record(File::RAPID, 14)?).map(Some)
    }

    pub fn edit_rapid_trigger(&mut self, change: RapidEdit) -> DeviceResult<RapidTrigger> {
        let _turn = self.acquire()?;
        let denied = || DeviceError::not_allowed("Choose a supported Rapid Trigger setting in Game Mode.");
        let wire = self.game_wire()?.ok_or_else(denied)?;
        let call = wire.call(&self.limit);
        if call.command(&[2, 0xe1, 0])?.first() != Some(&1) {
            return Err(denied());
        }
        let mut data = call.exact_record(File::RAPID, 14)?;
        let old = parse(&data)?;
        match change {
            RapidEdit::Enable(on) if old.can_toggle => {
                // Only the 1.0 mm pair has both reset bytes documented. Preserve both sensitivities.
                data[3] = if on { 9 } else { 19 };
                data[8] = u8::from(on);
            }
            RapidEdit::Press(v @ 1..=10) if old.enabled => data[10] = v,
            RapidEdit::Release(v @ 1..=10) if old.enabled => data[11] = v,
            _ => return Err(denied()),
        }
        let updated = parse(&data)?;
        if updated != old {
            call.access(File::RAPID, false, || {
                if !has_size(&call.command(&[9, 2])?, 14) {
                    return Err(invalid());
                }
                let mut packet = vec![6, 2];
                packet.extend(File::RAPID.encode(&data)?);
                call.write_once(&packet)
            })?;
            if call.exact_record(File::RAPID, 14)? != data {
                return Err(invalid());
            }
        }
        Ok(updated)
    }
}
