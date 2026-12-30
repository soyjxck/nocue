// SPDX-License-Identifier: GPL-3.0-or-later
// Public ABI layouts from NVIDIA nvml.h, AMD ADL adl_structures.h / adl_defines.h (MIT)
// and oneAPI Level Zero ze_api.h / zes_api.h (MIT). No SDK or driver is redistributed.
use std::ffi::c_void;

use super::gpu::Metric;

#[repr(C)]
#[derive(Default)]
pub(super) struct Utilization {
    pub gpu: u32,
    pub memory: u32,
}

#[repr(C)]
pub(super) struct Fan {
    pub version: u32,
    pub index: u32,
    pub rpm: u32,
}

impl Fan {
    pub fn first() -> Self {
        Self { version: (1 << 24) | size_of::<Self>() as u32, index: 0, rpm: u32::MAX }
    }
}

#[derive(Default)]
#[repr(C)]
pub(super) struct Field {
    pub id: u32,
    scope: u32,
    timestamp: i64,
    latency: i64,
    kind: u32,
    status: i32,
    value: u64,
}

impl Field {
    pub fn memory() -> Self {
        Self { id: 82, status: -1, ..Default::default() } // NVML_FI_DEV_MEMORY_TEMP
    }

    pub fn reading(&self) -> Option<f64> {
        // nvmlDeviceGetFieldValues may succeed while an individual field failed.
        if self.id != 82 || self.scope != 0 || self.status != 0 {
            return None;
        }
        match self.kind {
            0 => Some(f64::from_bits(self.value)),
            1 | 2 => Some(f64::from(self.value as u32)), // unsigned long is 32 bits on Windows
            3 => Some(self.value as f64),
            4 => Some(self.value as i64 as f64),
            5 => Some(f64::from(self.value as i32)),
            6 => Some(f64::from(self.value as u16)),
            _ => None,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Adapter {
    size: i32,
    pub index: i32,
    udid: [u8; 256],
    bus: i32,
    device: i32,
    function: i32,
    vendor: i32,
    name: [u8; 256],
    display: [u8; 256],
    present: i32,
    exist: i32,
    driver: [u8; 256],
    ext: [u8; 256],
    pnp: [u8; 256],
    os_index: i32,
}

impl Default for Adapter {
    fn default() -> Self {
        Self {
            size: size_of::<Self>() as i32,
            index: -1,
            udid: [0; 256],
            bus: -1,
            device: -1,
            function: -1,
            vendor: 0,
            name: [0; 256],
            display: [0; 256],
            present: 0,
            exist: 0,
            driver: [0; 256],
            ext: [0; 256],
            pnp: [0; 256],
            os_index: -1,
        }
    }
}

impl Adapter {
    #[cfg(test)]
    pub fn fake() -> Self {
        Self { bus: 5, device: 1, function: 0, index: 7, present: 1, vendor: 0x1002, ..Default::default() }
    }

    pub fn unique(adapters: &[Self]) -> Vec<i32> {
        let mut cards = Vec::new();
        let mut seen = Vec::new();
        for ad in adapters {
            // ADL can return several logical adapters per GPU and parse "1002" in base 10 on Windows.
            let amd = ad.vendor == 0x1002 || ad.udid.windows(8).any(|s| s.eq_ignore_ascii_case(b"VEN_1002"));
            let slot = (ad.bus, ad.device, ad.function);
            if amd
                && ad.present == 1
                && ad.index >= 0
                && (0..=255).contains(&ad.bus)
                && (0..32).contains(&ad.device)
                && (0..8).contains(&ad.function)
                && !seen.contains(&slot)
                && !cards.contains(&ad.index)
            {
                seen.push(slot);
                cards.push(ad.index);
            }
        }
        cards
    }
}

#[repr(C)]
pub(super) struct Log {
    size: i32,
    // ADLSingleSensorData entries are [supported, value].
    data: [[i32; 2]; 256],
}

impl Default for Log {
    fn default() -> Self {
        Self { size: size_of::<Self>() as i32, data: [[0; 2]; 256] }
    }
}

impl Log {
    #[cfg(test)]
    pub fn fake() -> Self {
        let mut log = Self::default();
        log.data[8] = [1, 54];
        log.data[27] = [1, 71];
        log
    }

    pub fn read(&self, metric: Metric) -> Option<f64> {
        let value = |n: usize| {
            let [supported, raw] = self.data[n];
            (supported == 1 && raw >= 0).then_some(f64::from(raw))
        };
        // ADL2_New_QueryPMLogData_Get, ADL_PMLOG_SENSORS. One query covers all metrics.
        match metric {
            Metric::Temperature => value(8).or_else(|| value(28)),
            Metric::Load => value(19),
            Metric::Power => value(73).or_else(|| value(23)),
            Metric::HotSpot => value(27).or_else(|| value(50)),
            Metric::Memory => value(9),
            Metric::Fan => value(14),
            Metric::Clock => value(1),
        }
    }
}

#[derive(Default)]
#[repr(C)]
struct CoreProperties {
    stype: u32,
    next: *mut c_void,
    kind: u32,
    vendor: u32,
    details: [u32; 4],
    max_alloc: u64,
    topology: [u32; 7],
    timer_resolution: u64,
    timestamp_bits: [u32; 2],
    uuid: [u8; 16],
    name: [[u8; 32]; 8],
}

#[derive(Default)]
#[repr(C)]
pub(super) struct DeviceProperties {
    stype: u32,
    next: *mut c_void,
    core: CoreProperties,
    subdevices: u32,
    strings: [[u8; 32]; 12],
}

impl DeviceProperties {
    #[cfg(test)]
    pub fn fake() -> Self {
        let mut props = Self::request();
        props.core.kind = 1;
        props.core.vendor = 0x8086;
        props
    }

    pub fn request() -> Self {
        Self { stype: 1, core: CoreProperties { stype: 3, ..Default::default() }, ..Default::default() }
    }
    pub fn intel_gpu(&self) -> bool {
        self.core.kind == 1 && self.core.vendor == 0x8086
    }
}

#[derive(Default)]
#[repr(C)]
pub(super) struct Domain {
    pub stype: u32,
    next: *mut c_void,
    pub kind: u32,
    on_subdevice: u8,
    subdevice: u32,
    // The rest of zes_temp_properties_t and zes_freq_properties_t fits in
    // three aligned words. zes_engine_properties_t ends after subdevice.
    tail: [u64; 3],
}

impl Domain {
    pub fn request(stype: u32) -> Self {
        Self { stype, kind: u32::MAX, ..Default::default() }
    }
}

#[repr(C)]
#[derive(Default)]
pub(super) struct Frequency {
    stype: u32,
    next: *const c_void,
    voltage: f64,
    request: f64,
    tdp: f64,
    efficient: f64,
    pub actual: f64,
    reasons: u32,
}

impl Frequency {
    pub fn request() -> Self {
        Self { stype: 0x1B, actual: -1.0, ..Default::default() }
    }
}

#[derive(Default, Copy, Clone)]
#[repr(C)]
pub(super) struct Counter {
    value: u64,
    time: u64,
}

impl Counter {
    #[cfg(test)]
    pub fn fake(value: u64, time: u64) -> Self {
        Self { value, time }
    }

    pub fn delta(previous: &mut Option<Self>, sample: Option<Self>) -> Option<f64> {
        // Sysman energy is in microjoules per microsecond. Engine activity
        // and its timestamp are in the same units, giving an active fraction.
        let old = std::mem::replace(previous, sample)?;
        let new = sample?;
        let dt = new.time.checked_sub(old.time)?;
        let increment = new.value.checked_sub(old.value)?;
        (dt > 0).then(|| increment as f64 / dt as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abi_sizes_match_windows_headers() {
        assert_eq!([size_of::<Fan>(), size_of::<Field>(), size_of::<Adapter>(), size_of::<Log>()], [12, 40, 1572, 2052]);
        if cfg!(target_pointer_width = "64") {
            assert_eq!(
                [size_of::<CoreProperties>(), size_of::<DeviceProperties>(), size_of::<Domain>(), size_of::<Frequency>()],
                [368, 776, 56, 64]
            );
        }
    }

    #[test]
    fn nvml_field_requires_both_the_requested_id_and_success() {
        let mut field = Field::memory();
        field.kind = 1;
        field.value = 62;
        assert_eq!(field.reading(), None);
        field.status = 0;
        assert_eq!(field.reading(), Some(62.0));
        field.id = 0;
        assert_eq!(field.reading(), None);
        assert_eq!(Fan::first().version, 0x0100000C);
    }

    #[test]
    fn adl_checks_support_filters_other_vendors_and_deduplicates_display_heads() {
        let mut adapter = Adapter { bus: 1, device: 0, function: 0, index: 1, present: 1, vendor: 1002, ..Default::default() };
        adapter.udid[..8].copy_from_slice(b"VEN_1002");
        let foreign = Adapter { vendor: 0x10de, bus: 2, index: 2, udid: [0; 256], ..adapter };
        assert_eq!(Adapter::unique(&[adapter, foreign, Adapter { index: 3, ..adapter }]), [1]);
        let mut log = Log::default();
        assert_eq!(log.read(Metric::HotSpot), None);
        for (metric, index) in [
            (Metric::HotSpot, 27),
            (Metric::Temperature, 8),
            (Metric::Memory, 9),
            (Metric::Clock, 1),
            (Metric::Fan, 14),
            (Metric::Load, 19),
            (Metric::Power, 23),
        ] {
            log.data[index] = [1, index as i32];
            assert_eq!(log.read(metric), Some(index as f64));
        }
        log.data[73] = [1, 265];
        assert_eq!(log.read(Metric::Power), Some(265.0));
        log.data[14] = [1, -1];
        assert_eq!(log.read(Metric::Fan), None);
    }

    #[test]
    fn sysman_counter_requires_consecutive_samples_without_a_reset() {
        let mut before = None;
        let mut read = |value, time| Counter::delta(&mut before, Some(Counter { value, time }));
        assert_eq!(read(10, 100), None);
        assert_eq!(read(60, 200), Some(0.5));
        assert_eq!(read(70, 200), None);
        assert_eq!(read(5, 300), None);
        assert_eq!(Counter::delta(&mut before, None), None);
        assert_eq!(Counter::delta(&mut before, Some(Counter { value: 15, time: 400 })), None);
    }
}
