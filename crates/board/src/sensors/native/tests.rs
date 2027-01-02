// SPDX-License-Identifier: GPL-3.0-or-later
//! Exercise the actual API call paths without loading any driver library.
use super::*;
use crate::sensors::gpu::Gpu;
use nocue_core::sensor::{SensorSource, Values, ids};

fn token(n: usize) -> Handle {
    // Opaque identifiers only. No callback dereferences a token.
    ptr::without_provenance_mut(n)
}

extern "C" fn ok() -> i32 {
    0
}

#[test]
fn nvml_enumerates_past_a_missing_board_and_preserves_units() {
    unsafe extern "C" fn count(p: *mut u32) -> i32 {
        // SAFETY: The binding supplies one writable count.
        unsafe { p.write(3) };
        0
    }
    unsafe extern "C" fn device(n: u32, p: *mut Handle) -> i32 {
        if n == 1 {
            return 1;
        }
        // SAFETY: The binding supplies one handle output.
        unsafe { p.write(token(n as usize + 1)) };
        0
    }
    unsafe extern "C" fn temp(h: Handle, kind: u32, p: *mut u32) -> i32 {
        if kind != 0 {
            return 1;
        }
        // SAFETY: The binding supplies a writable unsigned integer.
        unsafe { p.write(if h == token(1) { 45 } else { 61 }) };
        0
    }
    unsafe extern "C" fn power(h: Handle, p: *mut u32) -> i32 {
        if h != token(1) {
            return 1;
        }
        // SAFETY: The binding supplies a writable milliwatt count.
        unsafe { p.write(165_500) };
        0
    }
    unsafe extern "C" fn fan(h: Handle, p: *mut Fan) -> i32 {
        // SAFETY: The binding supplies a live, initialized nvmlFanSpeedInfo.
        let fan = unsafe { &mut *p };
        if h != token(3) || fan.version != 0x0100000C || fan.index != 0 {
            return 1;
        }
        fan.rpm = 1200;
        0
    }
    let mut source = Gpu::open(Nvidia {
        _dll: Dll(HMODULE::default()),
        cards: vec![],
        init: ok,
        shutdown: ok,
        count,
        device,
        temperature: Some(temp),
        utilization: None,
        power: Some(power),
        clock: None,
        fan: Some(fan),
        fields: None,
    })
    .unwrap();
    let mut values = Values::new();
    assert_eq!(source.sensors().len(), 4);
    source.read_into(&mut values);
    assert_eq!(values[ids::GPU_TEMPERATURE], 45.0);
    assert_eq!(values[ids::GPU_POWER], 165.5);
    assert!(!values.contains_key("gpu.2.temperature"));
    assert_eq!(values["gpu.3.temperature"], 61.0);
    assert_eq!(values["gpu.3.fan.rpm"], 1200.0);
    assert_eq!(values.len(), 4);
}

#[test]
fn adl_uses_adapter_index_and_discards_failed_logs() {
    unsafe extern "C" fn create(_: Alloc, flags: i32, p: *mut Handle) -> i32 {
        if flags != 1 {
            return 1;
        }
        // SAFETY: The binding supplies one writable context.
        unsafe { p.write(token(9)) };
        0
    }
    extern "C" fn destroy(_: Handle) -> i32 {
        0
    }
    unsafe extern "C" fn count(_: Handle, p: *mut i32) -> i32 {
        // SAFETY: The binding supplies one writable count.
        unsafe { p.write(1) };
        0
    }
    unsafe extern "C" fn list(_: Handle, p: *mut Adapter, size: i32) -> i32 {
        if size != 1572 {
            return 1;
        }
        // SAFETY: The binding supplied exactly one AdapterInfo.
        unsafe { p.write(Adapter::fake()) };
        0
    }
    unsafe extern "C" fn query(context: Handle, index: i32, p: *mut Log) -> i32 {
        if context != token(9) || index != 7 {
            return 1;
        }
        // SAFETY: The binding supplies one writable PMLog output.
        unsafe { p.write(Log::fake()) };
        0
    }
    extern "C" fn fail(_: Handle, _: i32, _: *mut Log) -> i32 {
        1
    }
    let mut source =
        Gpu::open(Radeon { _dll: Dll(HMODULE::default()), context: ptr::null_mut(), create, destroy, count, list, query, cards: vec![] })
            .unwrap();
    let mut values = Values::new();
    source.read_into(&mut values);
    assert_eq!(values[ids::GPU_TEMPERATURE], 54.0);
    assert_eq!(values[ids::GPU_HOTSPOT], 71.0);
    source.0.query = fail;
    source.read_into(&mut values);
    assert!(values.is_empty());
}

#[test]
fn sysman_enumerates_domains_and_uses_deltas_for_load_and_power() {
    extern "C" fn init(flags: u32) -> i32 {
        i32::from(flags != 0)
    }
    unsafe extern "C" fn drivers(n: *mut u32, p: *mut Handle) -> i32 {
        // SAFETY: The enumeration helper passes a count pointer, then at least one slot.
        unsafe { if p.is_null() { n.write(1) } else { p.write(token(1)) } }
        0
    }
    unsafe extern "C" fn list(_: Handle, n: *mut u32, p: *mut Handle) -> i32 {
        // SAFETY: This has the same count and array contract as drivers.
        unsafe { drivers(n, p) }
    }
    unsafe extern "C" fn props(_: Handle, p: *mut DeviceProperties) -> i32 {
        // SAFETY: The binding passes one writable device properties structure.
        unsafe { p.write(DeviceProperties::fake()) };
        0
    }
    unsafe extern "C" fn domain(_: Handle, p: *mut Domain) -> i32 {
        // SAFETY: Each domain request starts with the initialized shared prefix.
        let domain = unsafe { &mut *p };
        domain.kind = match domain.stype {
            0x14 => 2,
            5 | 9 => 0,
            _ => return 1,
        };
        0
    }
    unsafe extern "C" fn temp(_: Handle, p: *mut f64) -> i32 {
        // SAFETY: The temperature query provides one writable double.
        unsafe { p.write(48.25) };
        0
    }
    unsafe extern "C" fn counter(_: Handle, p: *mut Counter) -> i32 {
        // SAFETY: The energy and engine queries use identical pairs of u64.
        unsafe { p.write(Counter::fake(250, 1000)) };
        0
    }
    let domains = |stype| Domains { list: Some(list), properties: Some(domain), stype };
    let mut source = Gpu::open(Intel {
        _dll: Dll(HMODULE::default()),
        init,
        drivers,
        devices: list,
        properties: props,
        thermal: domains(0x14),
        frequency: domains(9),
        engines: domains(5),
        fans: None,
        card_power: None,
        power_domains: Some(list),
        temperature: Some(temp),
        clock: None,
        fan: None,
        energy: Some(counter),
        activity: Some(counter),
        cards: vec![],
    })
    .unwrap();
    let mut values = Values::new();
    source.read_into(&mut values);
    assert_eq!(values.len(), 1);
    assert_eq!(values[ids::GPU_MEMORY_TEMPERATURE], 48.25);
    let card = &mut source.0.cards[0];
    card.previous_power = Some(Counter::fake(0, 998));
    card.previous_activity = Some(Counter::fake(125, 500));
    source.read_into(&mut values);
    assert_eq!(values[ids::GPU_LOAD], 25.0);
    assert_eq!(values[ids::GPU_POWER], 125.0);
}
