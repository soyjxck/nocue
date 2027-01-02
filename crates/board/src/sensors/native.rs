// SPDX-License-Identifier: GPL-3.0-or-later
// Driver interfaces from NVIDIA nvml.h, AMD ADL adl.h / adapter.h / overdrive8.h (MIT)
// and oneAPI Level Zero zes_api.h (MIT). Only query exports are bound.
use super::{
    formats::*,
    gpu::{Graphics, MAX_CARDS, Metric},
};
use std::{
    ffi::{OsString, c_void},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr,
};
use windows::{
    Win32::{
        Foundation::{FARPROC, FreeLibrary, HMODULE},
        System::{
            LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
            Memory::{LMEM_FIXED, LocalAlloc},
            SystemInformation::GetSystemDirectoryW,
        },
    },
    core::{PCWSTR, s},
};

mod disk;
mod display;
mod wmi;
pub(super) use disk::{disks, open_disk};
pub(super) use display::adapters;
pub(super) use wmi::fan_headers;

pub(super) fn external_feed() -> Option<String> {
    use windows::{
        Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_NOEXPAND, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY, RegGetValueW},
        core::w,
    };

    let mut data = [0u16; 1024];
    let mut bytes = size_of_val(&data) as u32;
    // SAFETY: Both names are fixed and terminated. RegGetValueW receives the actual buffer capacity in bytes.
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SOFTWARE\noCUE\SensorFeed"),
            w!("Temperatures"),
            RRF_RT_REG_SZ | RRF_NOEXPAND | RRF_SUBKEY_WOW6464KEY,
            None,
            Some(data.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    }
    .ok()
    .ok()?;
    if !bytes.is_multiple_of(2) {
        return None;
    }
    String::from_utf16(data.get(..bytes as usize / 2)?.strip_suffix(&[0])?).ok()
}

type Handle = *mut c_void;
struct Dll(HMODULE);

impl Drop for Dll {
    fn drop(&mut self) {
        #[cfg(test)]
        if self.0.0.is_null() {
            return; // Function table made of fakes, no Windows module.
        }
        // SAFETY: The single reference acquired by LoadLibraryExW outlives all calls through the function pointers.
        let _ = unsafe { FreeLibrary(self.0) };
    }
}

fn dll_path(system: &Path, name: &str) -> Option<PathBuf> {
    (system.is_absolute() && matches!(name, "nvml.dll" | "atiadlxx.dll" | "ze_loader.dll")).then(|| system.join(name))
}

impl Dll {
    fn load(name: &str) -> Option<Self> {
        let mut buffer = [0u16; 260];
        // SAFETY: The slice provides writable storage and its exact capacity to Windows.
        let length = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
        if length == 0 || length >= buffer.len() {
            return None;
        }
        let system = OsString::from_wide(&buffer[..length]);
        let path = dll_path(Path::new(&system), name)?;
        let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: The absolute, NUL-terminated path lives across the call. Dependencies are restricted to System32 too.
        Some(Self(unsafe { LoadLibraryExW(PCWSTR(wide.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.ok()?))
    }
}

macro_rules! export {
    ($dll:ident,$name:literal,$signature:ty) => {{
        // SAFETY: All call sites pair fixed export names with the SDK signatures.
        // FARPROC and the typed optional function pointer share the null representation.
        unsafe { std::mem::transmute::<FARPROC, Option<$signature>>(GetProcAddress($dll.0, s!($name))) }
    }};
}

type Control = unsafe extern "C" fn() -> i32;
type Count = unsafe extern "C" fn(*mut u32) -> i32;
type GetDevice = unsafe extern "C" fn(u32, *mut Handle) -> i32;
type Select = unsafe extern "C" fn(Handle, u32, *mut u32) -> i32;
type Query<T> = unsafe extern "C" fn(Handle, *mut T) -> i32;
type Fields = unsafe extern "C" fn(Handle, i32, *mut Field) -> i32;

pub(super) struct Nvidia {
    _dll: Dll,
    cards: Vec<Option<Handle>>,
    init: Control,
    shutdown: Control,
    count: Count,
    device: GetDevice,
    temperature: Option<Select>,
    utilization: Option<Query<Utilization>>,
    power: Option<Query<u32>>,
    clock: Option<Select>,
    fan: Option<Query<Fan>>,
    fields: Option<Fields>,
}

// SAFETY: NVML is thread safe. The DLL and device handles are process-wide and owned together.
unsafe impl Send for Nvidia {}

impl Nvidia {
    pub(super) fn load() -> Option<Self> {
        let dll = Dll::load("nvml.dll")?;
        Some(Self {
            init: export!(dll, "nvmlInit_v2", Control)?,
            shutdown: export!(dll, "nvmlShutdown", Control)?,
            count: export!(dll, "nvmlDeviceGetCount_v2", Count)?,
            device: export!(dll, "nvmlDeviceGetHandleByIndex_v2", GetDevice)?,
            temperature: export!(dll, "nvmlDeviceGetTemperature", Select),
            utilization: export!(dll, "nvmlDeviceGetUtilizationRates", Query<Utilization>),
            power: export!(dll, "nvmlDeviceGetPowerUsage", Query<u32>),
            clock: export!(dll, "nvmlDeviceGetClockInfo", Select),
            fan: export!(dll, "nvmlDeviceGetFanSpeedRPM", Query<Fan>),
            fields: export!(dll, "nvmlDeviceGetFieldValues", Fields),
            cards: Vec::new(),
            _dll: dll,
        })
    }

    fn sample(&self, device: Handle, metric: Metric) -> Option<f64> {
        let mut value = u32::MAX;
        let mut utilization = Utilization { gpu: u32::MAX, memory: u32::MAX };
        let mut fan = Fan::first();
        let mut field = Field::memory();
        // SAFETY: device came from this initialized DLL. All outputs have the documented ABI.
        // Selectors 0 are NVML_TEMPERATURE_GPU and NVML_CLOCK_GRAPHICS, respectively.
        unsafe {
            match metric {
                Metric::Temperature => (self.temperature?(device, 0, &mut value) == 0).then_some(f64::from(value)),
                Metric::Load => (self.utilization?(device, &mut utilization) == 0).then_some(f64::from(utilization.gpu)),
                Metric::Power => (self.power?(device, &mut value) == 0).then_some(f64::from(value) / 1000.0),
                Metric::Clock => (self.clock?(device, 0, &mut value) == 0).then_some(f64::from(value)),
                Metric::Fan => (self.fan?(device, &mut fan) == 0 && fan.index == 0).then_some(f64::from(fan.rpm)),
                Metric::Memory if self.fields?(device, 1, &mut field) == 0 => field.reading(),
                _ => None,
            }
        }
    }
}

impl Graphics for Nvidia {
    fn init(&mut self) -> bool {
        // SAFETY: This symbol belongs to the retained DLL and takes no arguments.
        unsafe { (self.init)() == 0 }
    }
    fn devices(&mut self) -> usize {
        let mut count = 0;
        // SAFETY: NVML is initialized. The count and handle outputs are writable.
        unsafe {
            if (self.count)(&mut count) != 0 || count as usize > MAX_CARDS {
                return 0;
            }
            for index in 0..count {
                let mut device = ptr::null_mut();
                let valid = (self.device)(index, &mut device) == 0 && !device.is_null() && !self.cards.contains(&Some(device));
                self.cards.push(valid.then_some(device));
            }
        }
        self.cards.len()
    }
    fn supports(&self, device: usize, metric: Metric) -> bool {
        // An exported query may still be unsupported by this board. Check it once at enumeration.
        self.cards.get(device).and_then(|&card| self.sample(card?, metric)).is_some_and(|v| metric.valid(v))
    }
    fn read(&mut self, device: usize, metric: Metric) -> Option<f64> {
        self.sample((*self.cards.get(device)?)?, metric)
    }
    fn shutdown(&mut self) {
        self.cards.clear();
        // SAFETY: Gpu::drop balances a successful nvmlInit_v2 before the DLL is unloaded.
        let _ = unsafe { (self.shutdown)() };
    }
}

type Alloc = extern "system" fn(i32) -> Handle;
type AdlCreate = unsafe extern "C" fn(Alloc, i32, *mut Handle) -> i32;
type AdlList = unsafe extern "C" fn(Handle, *mut Adapter, i32) -> i32;
type AdlQuery = unsafe extern "C" fn(Handle, i32, *mut Log) -> i32;
type AdlDestroy = unsafe extern "C" fn(Handle) -> i32;

extern "system" fn allocate(size: i32) -> Handle {
    // ADL requires a client allocator. All our query functions use caller-owned buffers.
    if !(1..=16_777_216).contains(&size) {
        return ptr::null_mut();
    }
    // SAFETY: The bounded positive byte count requests fixed storage, or null on failure.
    unsafe { LocalAlloc(LMEM_FIXED, size as usize) }.map_or(ptr::null_mut(), |p| p.0)
}

pub(super) struct Radeon {
    _dll: Dll,
    context: Handle,
    create: AdlCreate,
    destroy: AdlDestroy,
    count: Query<i32>,
    list: AdlList,
    query: AdlQuery,
    cards: Vec<(i32, Option<Log>)>,
}

// SAFETY: ADL2 uses a private context with no thread-affine objects. A single owner serializes calls and destruction.
unsafe impl Send for Radeon {}

impl Radeon {
    pub(super) fn load() -> Option<Self> {
        let dll = Dll::load("atiadlxx.dll")?;
        Some(Self {
            create: export!(dll, "ADL2_Main_Control_Create", AdlCreate)?,
            destroy: export!(dll, "ADL2_Main_Control_Destroy", AdlDestroy)?,
            count: export!(dll, "ADL2_Adapter_NumberOfAdapters_Get", Query<i32>)?,
            list: export!(dll, "ADL2_Adapter_AdapterInfo_Get", AdlList)?,
            query: export!(dll, "ADL2_New_QueryPMLogData_Get", AdlQuery)?,
            context: ptr::null_mut(),
            cards: vec![],
            _dll: dll,
        })
    }
}

impl Graphics for Radeon {
    fn init(&mut self) -> bool {
        // SAFETY: The static allocator outlives the context. ADL receives writable handle storage.
        unsafe { (self.create)(allocate, 1, &mut self.context) == 0 && !self.context.is_null() }
    }
    fn devices(&mut self) -> usize {
        let mut count = 0;
        // SAFETY: ADL receives the size in bytes of the initialized, bounded array of AdapterInfo.
        let adapters = unsafe {
            if (self.count)(self.context, &mut count) != 0 || !(1..=128).contains(&count) {
                return 0;
            }
            let mut adapters = vec![Adapter::default(); count as usize];
            let bytes = size_of_val(adapters.as_slice()) as i32;
            if (self.list)(self.context, adapters.as_mut_ptr(), bytes) != 0 {
                return 0;
            }
            adapters
        };
        for index in Adapter::unique(&adapters).into_iter().take(MAX_CARDS) {
            self.cards.push((index, None));
            self.refresh(self.cards.len() - 1);
        }
        self.cards.len()
    }
    fn supports(&self, device: usize, metric: Metric) -> bool {
        self.cards.get(device).and_then(|(_, log)| log.as_ref()?.read(metric)).is_some()
    }
    fn refresh(&mut self, device: usize) {
        let Some((index, log)) = self.cards.get_mut(device) else { return };
        let mut next = Log::default();
        // SAFETY: This is a live context and adapter index returned by ADL. next is one writable ADLPMLogDataOutput.
        *log = (unsafe { (self.query)(self.context, *index, &mut next) } == 0).then_some(next);
    }
    fn read(&mut self, device: usize, metric: Metric) -> Option<f64> {
        self.cards.get(device)?.1.as_ref()?.read(metric)
    }
    fn shutdown(&mut self) {
        // SAFETY: Called once for each successfully created ADL2 context while the DLL is still loaded.
        let _ = unsafe { (self.destroy)(self.context) };
        self.context = ptr::null_mut();
    }
}

type ZesInit = unsafe extern "C" fn(u32) -> i32;
type Drivers = unsafe extern "C" fn(*mut u32, *mut Handle) -> i32;
type Enumerate = unsafe extern "C" fn(Handle, *mut u32, *mut Handle) -> i32;
type FanSpeed = unsafe extern "C" fn(Handle, u32, *mut i32) -> i32;

struct Domains {
    list: Option<Enumerate>,
    properties: Option<Query<Domain>>,
    stype: u32,
}

#[derive(Default)]
struct IntelCard {
    temperature: Option<Handle>,
    memory: Option<Handle>,
    frequency: Option<Handle>,
    fan: Option<Handle>,
    power: Option<Handle>,
    engine: Option<Handle>,
    previous_power: Option<Counter>,
    previous_activity: Option<Counter>,
}

pub(super) struct Intel {
    _dll: Dll,
    init: ZesInit,
    drivers: Drivers,
    devices: Enumerate,
    properties: Query<DeviceProperties>,
    thermal: Domains,
    frequency: Domains,
    engines: Domains,
    fans: Option<Enumerate>,
    card_power: Option<Query<Handle>>,
    power_domains: Option<Enumerate>,
    temperature: Option<Query<f64>>,
    clock: Option<Query<Frequency>>,
    fan: Option<FanSpeed>,
    energy: Option<Query<Counter>>,
    activity: Option<Query<Counter>>,
    cards: Vec<IntelCard>,
}

// SAFETY: Process-wide Sysman handles remain tied to this one library. These queries support simultaneous threads.
// Only one thread at a time has the mutable source and no handle escapes.
unsafe impl Send for Intel {}

fn handles(query: impl Fn(&mut u32, *mut Handle) -> i32) -> Vec<Handle> {
    let mut count = 0;
    if query(&mut count, ptr::null_mut()) != 0 || !(1..=256).contains(&count) {
        return vec![];
    }
    let mut result = vec![ptr::null_mut(); count as usize];
    if query(&mut count, result.as_mut_ptr()) != 0 || count as usize > result.len() {
        return vec![];
    }
    result.truncate(count as usize);
    // Compacting a partial list can make the next card inherit a missing one's index.
    if result.iter().any(|v| v.is_null()) {
        return vec![];
    }
    result
}

fn enumerate(list: Option<Enumerate>, handle: Handle) -> Vec<Handle> {
    let Some(list) = list else { return vec![] };
    // SAFETY: The enumeration symbol and live parent handle are paired at each call site.
    // handles supplies null for the count query, then room for the specified number of pointers.
    handles(|n, buf| unsafe { list(handle, n, buf) })
}

impl Domains {
    fn get(&self, device: Handle) -> Vec<(u32, Handle)> {
        let Some(properties) = self.properties else { return vec![] };
        enumerate(self.list, device)
            .into_iter()
            .filter_map(|handle| {
                let mut data = Domain::request(self.stype);
                // SAFETY: Each pair of enumeration and properties symbols uses the matching stype.
                // Domain has the common C prefix and room for the largest of the three structures.
                (unsafe { properties(handle, &mut data) } == 0).then_some((data.kind, handle))
            })
            .collect()
    }
}

impl Intel {
    pub(super) fn load() -> Option<Self> {
        let dll = Dll::load("ze_loader.dll")?;
        Some(Self {
            init: export!(dll, "zesInit", ZesInit)?,
            drivers: export!(dll, "zesDriverGet", Drivers)?,
            devices: export!(dll, "zesDeviceGet", Enumerate)?,
            properties: export!(dll, "zesDeviceGetProperties", Query<DeviceProperties>)?,
            thermal: Domains {
                list: export!(dll, "zesDeviceEnumTemperatureSensors", Enumerate),
                properties: export!(dll, "zesTemperatureGetProperties", Query<Domain>),
                stype: 0x14,
            },
            frequency: Domains {
                list: export!(dll, "zesDeviceEnumFrequencyDomains", Enumerate),
                properties: export!(dll, "zesFrequencyGetProperties", Query<Domain>),
                stype: 0x09,
            },
            engines: Domains {
                list: export!(dll, "zesDeviceEnumEngineGroups", Enumerate),
                properties: export!(dll, "zesEngineGetProperties", Query<Domain>),
                stype: 0x05,
            },
            fans: export!(dll, "zesDeviceEnumFans", Enumerate),
            card_power: export!(dll, "zesDeviceGetCardPowerDomain", Query<Handle>),
            power_domains: export!(dll, "zesDeviceEnumPowerDomains", Enumerate),
            temperature: export!(dll, "zesTemperatureGetState", Query<f64>),
            clock: export!(dll, "zesFrequencyGetState", Query<Frequency>),
            fan: export!(dll, "zesFanGetState", FanSpeed),
            energy: export!(dll, "zesPowerGetEnergyCounter", Query<Counter>),
            activity: export!(dll, "zesEngineGetActivity", Query<Counter>),
            cards: vec![],
            _dll: dll,
        })
    }

    fn card(&self, device: Handle) -> Option<IntelCard> {
        let mut props = DeviceProperties::request();
        // SAFETY: This handle came from zesDeviceGet. The properties and its nested core specify both structure types.
        if unsafe { (self.properties)(device, &mut props) } != 0 {
            // Keep the enumeration position until the next successful probe.
            return Some(IntelCard::default());
        }
        if !props.intel_gpu() {
            return None;
        }
        let find = |list: &[(u32, Handle)], kind| list.iter().find(|(t, _)| *t == kind).map(|(_, h)| *h);
        let thermal = self.thermal.get(device);
        let mut power = ptr::null_mut();
        // SAFETY: This optional export receives one writable domain handle for the live device.
        let card_power = self.card_power.is_some_and(|query| unsafe { query(device, &mut power) == 0 && !power.is_null() });
        let power = if card_power {
            Some(power)
        } else {
            match enumerate(self.power_domains, device).as_slice() {
                [only] => Some(*only),
                _ => None,
            }
        };
        Some(IntelCard {
            temperature: find(&thermal, 1).or_else(|| find(&thermal, 0)),
            memory: find(&thermal, 2),
            frequency: find(&self.frequency.get(device), 0),
            engine: find(&self.engines.get(device), 0),
            fan: enumerate(self.fans, device).first().copied(),
            power,
            ..Default::default()
        })
    }
}

impl Graphics for Intel {
    fn init(&mut self) -> bool {
        // SAFETY: Standalone Sysman initialization takes zero flags and no context.
        unsafe { (self.init)(0) == 0 }
    }

    fn devices(&mut self) -> usize {
        // SAFETY: handles first queries the count, then provides that many writable slots.
        for driver in handles(|n, p| unsafe { (self.drivers)(n, p) }).into_iter().take(MAX_CARDS) {
            for device in enumerate(Some(self.devices), driver).into_iter().take(MAX_CARDS) {
                if let Some(card) = self.card(device) {
                    self.cards.push(card);
                    if self.cards.len() == MAX_CARDS {
                        return MAX_CARDS;
                    }
                }
            }
        }
        self.cards.len()
    }

    fn supports(&self, device: usize, metric: Metric) -> bool {
        let Some(card) = self.cards.get(device) else { return false };
        match metric {
            Metric::Temperature => card.temperature.is_some() && self.temperature.is_some(),
            Metric::Memory => card.memory.is_some() && self.temperature.is_some(),
            Metric::Load => card.engine.is_some() && self.activity.is_some(),
            Metric::Power => card.power.is_some() && self.energy.is_some(),
            Metric::Clock => card.frequency.is_some() && self.clock.is_some(),
            Metric::Fan => card.fan.is_some() && self.fan.is_some(),
            Metric::HotSpot => false,
        }
    }

    fn read(&mut self, device: usize, metric: Metric) -> Option<f64> {
        let card = self.cards.get_mut(device)?;
        let mut counter = Counter::default();
        let mut temperature = f64::NAN;
        let mut frequency = Frequency::request();
        let mut rpm = -1;
        // SAFETY: Each symbol receives only a handle of the corresponding domain and one
        // writable SDK output. The loader stays alive. Fan units 0 means RPM.
        unsafe {
            match metric {
                Metric::Temperature | Metric::Memory => {
                    let sensor = if metric == Metric::Temperature { card.temperature } else { card.memory };
                    (self.temperature?(sensor?, &mut temperature) == 0).then_some(temperature)
                }
                Metric::Clock => (self.clock?(card.frequency?, &mut frequency) == 0).then_some(frequency.actual),
                Metric::Fan => (self.fan?(card.fan?, 0, &mut rpm) == 0).then_some(f64::from(rpm)),
                Metric::Load => {
                    let sample = (self.activity?(card.engine?, &mut counter) == 0).then_some(counter);
                    Counter::delta(&mut card.previous_activity, sample).map(|fraction| fraction * 100.0)
                }
                Metric::Power => {
                    let sample = (self.energy?(card.power?, &mut counter) == 0).then_some(counter);
                    Counter::delta(&mut card.previous_power, sample)
                }
                Metric::HotSpot => None,
            }
        }
    }

    fn shutdown(&mut self) {
        // Sysman has no matching zesShutdown. Device and domain handles are owned by its loader.
        self.cards.clear();
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[test]
fn only_absolute_system_paths_are_accepted() {
    for name in ["nvml.dll", "atiadlxx.dll", "ze_loader.dll"] {
        assert_eq!(dll_path(Path::new("System32"), name), None);
        assert_eq!(dll_path(Path::new(r"\System32"), name), None);
        assert_eq!(dll_path(Path::new(r"D:\Windows\System32"), name), Some(PathBuf::from(r"D:\Windows\System32").join(name)));
    }
    assert!(dll_path(Path::new(r"D:\Windows\System32"), r"..\nvml.dll").is_none());
}

#[cfg(test)]
#[test]
fn count_changes_and_zero_or_excessive_counts_are_rejected() {
    for bad in [0, 257, u32::MAX] {
        assert!(
            handles(|n, _| {
                *n = bad;
                0
            })
            .is_empty()
        );
    }
    assert!(
        handles(|n, p| {
            *n = if p.is_null() { 2 } else { 3 };
            0
        })
        .is_empty()
    );
    assert!(
        handles(|n, _| {
            *n = 1;
            -1
        })
        .is_empty()
    );
}
