// SPDX-License-Identifier: GPL-3.0-or-later
//! Basic Bluetooth pairing on the app's worker threads. Windows handles any
//! ceremony, including PINs. No radio addresses or pairing material go to the service.
//! https://learn.microsoft.com/windows/apps/develop/devices-sensors/pair-devices
//! https://learn.microsoft.com/windows/uwp/devices-sensors/enumerate-devices

use nocue_core::pairing::{self, Model};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, TryLockError,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
    },
    time::{Duration, Instant},
};
use windows::{
    Devices::{
        Bluetooth::{BluetoothDevice, BluetoothLEDevice},
        Enumeration::{
            DeviceInformation, DeviceInformationKind, DeviceInformationPairing, DeviceInformationUpdate,
            DevicePairingResultStatus as Status, DeviceWatcher, DeviceWatcherStatus,
        },
    },
    Foundation::{AsyncStatus, Collections::IIterable, IAsyncOperation, TypedEventHandler},
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::{HSTRING, RuntimeType},
};

const DISCOVERY: Duration = Duration::from_secs(10);
const FRESH: Duration = Duration::from_secs(90);
const OFFLINE: &str = "Windows could not scan. Turn on Bluetooth and check Bluetooth permissions in Windows Settings.";
const EXPIRED: &str = "The Bluetooth selection changed or expired. Check the model and scan again.";
const AMBIGUOUS: &str = "Several devices match that model. Leave only yours in pairing mode and scan again.";
const UNCONFIRMED: &str = "Windows could not confirm the result. Check Bluetooth devices in Windows Settings before trying again.";
const KIND: DeviceInformationKind = DeviceInformationKind::AssociationEndpoint;

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
enum Radio {
    LowEnergy,
    Classic,
}

/// A one-use selection from an interactive scan. The opaque Windows endpoint
/// ID is never a label, a UI key, a log message or an input from the user.
#[derive(Clone)]
pub struct Candidate {
    pid: u16,
    name: String,
    radio: Radio,
    id: String,
    scanned: Instant,
    used: Arc<AtomicBool>,
}

impl Candidate {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn transport(&self) -> &'static str {
        match self.radio {
            Radio::LowEnergy => "Bluetooth LE",
            Radio::Classic => "Bluetooth Classic",
        }
    }
}

#[cfg(test)]
pub(crate) fn fake(name: &str) -> Candidate {
    Candidate {
        pid: 0,
        name: name.into(),
        radio: Radio::LowEnergy,
        id: "synthetic-endpoint".into(),
        scanned: Instant::now(),
        used: Arc::default(),
    }
}

fn eligible(pid: u16) -> Result<&'static Model, String> {
    pairing::model(pid).filter(|m| m.bluetooth).ok_or_else(|| "Choose a model with Bluetooth instructions first.".into())
}

// Names are untrusted hints. Keep variant markers (AIR, SE, TKL, etc.) and
// compare the entire model, so for instance a K70 never matches a K70 MINI.
fn model_name(name: &str, kind: &str) -> Option<String> {
    if name.is_empty() || name.len() > 80 || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b" +-_().".contains(&b)) {
        return None;
    }
    let upper = name.to_ascii_uppercase().replace('+', " PLUS ");
    let mut key = String::new();
    for part in upper.split(|c: char| !c.is_ascii_alphanumeric()) {
        if !part.eq_ignore_ascii_case(kind) && !matches!(part, "CORSAIR" | "GAMING" | "WIRELESS" | "RGB" | "BLUETOOTH" | "BLE" | "BT") {
            key.push_str(part);
        }
    }
    if key == "VANGUARDAIR99" {
        key = "VANGUARD99AIR".into();
    }
    (!key.is_empty()).then_some(key)
}

struct Endpoint<T> {
    id: String,
    name: String,
    paired: bool,
    available: bool,
    handle: T,
}

fn candidates<T>(model: &Model, found: impl IntoIterator<Item = (Radio, Endpoint<T>)>) -> Result<Vec<Candidate>, String> {
    let expected = model_name(model.name, model.kind).ok_or(EXPIRED)?;
    let mut list = BTreeMap::new();
    for (radio, item) in found {
        if item.paired || !item.available || model_name(&item.name, model.kind).as_ref() != Some(&expected) {
            continue;
        }
        // No default or "first" choice when two nearby devices could look alike.
        if list.contains_key(&radio) {
            return Err(AMBIGUOUS.into());
        }
        list.insert(
            radio,
            Candidate { pid: model.pid, name: item.name, radio, id: item.id, scanned: Instant::now(), used: Arc::default() },
        );
    }
    if list.is_empty() {
        return Err("No matching device found. Check Bluetooth, put the device in pairing mode and scan again. For other names use Windows Settings.".into());
    }
    Ok(list.into_values().collect())
}

// One manual confirmation authorizes one request, including across clones.
// Reopen the exact endpoint immediately before pairing and again after it.
// Never replace a missing selection with a new device of the same name.
fn pair_with<T>(
    pid: u16,
    selected: Candidate,
    mut read: impl FnMut(&str) -> Option<Endpoint<T>>,
    request: impl FnOnce(T) -> Result<Status, String>,
) -> Result<String, String> {
    let model = eligible(pid)?;
    if selected.pid != pid || selected.scanned.elapsed() >= FRESH || selected.used.swap(true, Ordering::AcqRel) {
        return Err(EXPIRED.into());
    }
    let mut same = || read(&selected.id).filter(|e| e.id == selected.id && e.name == selected.name);
    let before = same().ok_or(EXPIRED)?;
    if before.paired {
        return Ok(format!("Windows already has a pairing for {}.", model.name));
    }
    if !before.available || selected.scanned.elapsed() >= FRESH {
        return Err(EXPIRED.into());
    }
    match request(before.handle)? {
        Status::Paired | Status::AlreadyPaired => {
            if same().is_some_and(|e| e.paired) {
                Ok(format!("Windows confirmed Bluetooth pairing for {}.", selected.name))
            } else {
                Err(UNCONFIRMED.into())
            }
        }
        Status::PairingCanceled | Status::RejectedByHandler => Err("Bluetooth pairing was cancelled.".into()),
        Status::AuthenticationTimeout | Status::NotReadyToPair => Err("Put the device back in pairing mode and scan again.".into()),
        Status::AccessDenied | Status::AuthenticationNotAllowed => {
            Err("Windows denied pairing. Check Bluetooth access in Windows Settings.".into())
        }
        Status::AuthenticationFailure | Status::ConnectionRejected => {
            Err("Pairing was rejected. Check the device and any code shown by Windows.".into())
        }
        Status::OperationAlreadyInProgress => Err("Another pairing is in progress. Finish that one first.".into()),
        Status::RemoteDeviceHasAssociation | Status::TooManyConnections => {
            Err("Check the active Bluetooth slot and connections to other computers.".into())
        }
        Status::NoSupportedProfiles | Status::ProtectionLevelCouldNotBeMet => {
            Err("The device and Windows cannot agree on a supported Bluetooth connection.".into())
        }
        _ => Err("Windows could not pair the device. Check Bluetooth in Windows Settings.".into()),
    }
}

fn on_worker<T>(work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    if cfg!(test) {
        return Err("Windows Bluetooth access is disabled in tests.".into());
    }
    // Changing pages drops the pending UI result, but a watcher may still be
    // active. Do not start a second discovery or queue pairing behind one.
    static ACTIVE: Mutex<()> = Mutex::new(());
    let _job = match ACTIVE.try_lock() {
        Ok(guard) => guard,
        Err(TryLockError::Poisoned(err)) => err.into_inner(),
        Err(TryLockError::WouldBlock) => return Err("Wait for the previous Bluetooth request to finish and try again.".into()),
    };
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: One matching successful initialization on this same worker.
            unsafe { RoUninitialize() };
        }
    }
    // SAFETY: Initialize only this calling thread. Do not continue on a conflicting apartment.
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|_| OFFLINE)?;
    let _apartment = Apartment;
    work()
}

fn properties() -> IIterable<HSTRING> {
    IIterable::from(Vec::new())
}

fn id(value: HSTRING) -> Option<String> {
    if value.is_empty() || value.len() > 1024 || value.contains(&0) {
        return None;
    }
    String::from_utf16(&value).ok()
}

fn describe(info: &DeviceInformation) -> Option<Endpoint<DeviceInformationPairing>> {
    let name = info.Name().ok()?;
    if info.Kind().ok()? != KIND || name.len() > 80 {
        return None;
    }
    let pairing = info.Pairing().ok()?;
    let paired = pairing.IsPaired().ok()?;
    Some(Endpoint {
        id: id(info.Id().ok()?)?,
        name: String::from_utf16(&name).ok()?,
        paired,
        available: !paired && pairing.CanPair().ok()?,
        handle: pairing,
    })
}

// Event callbacks only enqueue agile WinRT objects. Name updates often arrive
// after the first Bluetooth advertisement. Apply them in order on the worker.
enum Event {
    Add(DeviceInformation),
    Update(DeviceInformationUpdate),
    Remove(DeviceInformationUpdate),
}

#[derive(Clone)]
struct Feed {
    tx: SyncSender<(Radio, Event)>,
    overflow: Arc<AtomicBool>,
}

impl Feed {
    fn send(&self, radio: Radio, event: Event) {
        if self.tx.try_send((radio, event)).is_err() {
            self.overflow.store(true, Ordering::Release);
        }
    }
}

struct Search(DeviceWatcher);

impl Drop for Search {
    fn drop(&mut self) {
        // No callback captures the watcher itself. Late callbacks only see a
        // bounded channel whose receiver is discarded when the scan ends.
        let _ = self.0.Stop();
    }
}

impl Search {
    fn start(radio: Radio, feed: Feed) -> windows::core::Result<Self> {
        let filter = match radio {
            Radio::Classic => BluetoothDevice::GetDeviceSelectorFromPairingState(false)?,
            Radio::LowEnergy => BluetoothLEDevice::GetDeviceSelectorFromPairingState(false)?,
        };
        let watcher = DeviceInformation::CreateWatcherWithKindAqsFilterAndAdditionalProperties(&filter, &properties(), KIND)?;
        let add = feed.clone();
        watcher.Added(&TypedEventHandler::<DeviceWatcher, DeviceInformation>::new(move |_, arg| {
            if let Some(info) = arg.cloned() {
                add.send(radio, Event::Add(info));
            }
            Ok(())
        }))?;
        let update = feed.clone();
        watcher.Updated(&TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(move |_, arg| {
            if let Some(info) = arg.cloned() {
                update.send(radio, Event::Update(info));
            }
            Ok(())
        }))?;
        watcher.Removed(&TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(move |_, arg| {
            if let Some(info) = arg.cloned() {
                feed.send(radio, Event::Remove(info));
            }
            Ok(())
        }))?;
        watcher.Start()?;
        Ok(Self(watcher))
    }

    fn active(&self) -> bool {
        matches!(self.0.Status(), Ok(DeviceWatcherStatus::Started | DeviceWatcherStatus::EnumerationCompleted))
    }
}

pub fn scan(pid: u16) -> Result<Vec<Candidate>, String> {
    let model = eligible(pid)?;
    on_worker(|| {
        let (tx, rx) = mpsc::sync_channel(512);
        let feed = Feed { tx, overflow: Arc::default() };
        let mut searches = BTreeMap::new();
        for radio in [Radio::LowEnergy, Radio::Classic] {
            if let Ok(watcher) = Search::start(radio, feed.clone()) {
                searches.insert(radio, watcher);
            }
        }
        let started = Instant::now();
        let mut seen = BTreeMap::new();
        while started.elapsed() < DISCOVERY {
            if feed.overflow.load(Ordering::Acquire) || seen.len() > 512 {
                return Err("Too many Bluetooth updates. Move closer to your device and scan again.".into());
            }
            if !searches.values().any(Search::active) {
                return Err(OFFLINE.into());
            }
            let Ok((radio, event)) = rx.recv_timeout(Duration::from_millis(150)) else { continue };
            match event {
                Event::Add(device) => {
                    if let Some(key) = device.Id().ok().and_then(id) {
                        seen.insert((radio, key), device);
                    }
                }
                Event::Update(change) => {
                    if let Some(key) = change.Id().ok().and_then(id)
                        && let Some(device) = seen.get(&(radio, key.clone()))
                        && device.Update(&change).is_err()
                    {
                        seen.remove(&(radio, key));
                    }
                }
                Event::Remove(change) => {
                    if let Some(key) = change.Id().ok().and_then(id) {
                        seen.remove(&(radio, key));
                    }
                }
            }
        }
        searches.retain(|_, s| s.active());
        if searches.is_empty() || feed.overflow.load(Ordering::Acquire) {
            return Err(OFFLINE.into());
        }
        let matches = seen.into_iter().filter_map(|((radio, _), device)| {
            searches.get(&radio)?;
            Some((radio, describe(&device)?))
        });
        candidates(model, matches)
    })
}

fn wait<T: RuntimeType + 'static>(op: IAsyncOperation<T>, limit: Duration) -> Option<T> {
    let started = Instant::now();
    while op.Status().ok()? == AsyncStatus::Started {
        if started.elapsed() >= limit {
            let _ = op.Cancel();
            return None;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    op.GetResults().ok()
}

fn refresh(selected: &str) -> Option<Endpoint<DeviceInformationPairing>> {
    let read = DeviceInformation::CreateFromIdAsyncWithKindAndAdditionalProperties(&HSTRING::from(selected), &properties(), KIND).ok()?;
    describe(&wait(read, Duration::from_secs(5))?)
}

pub fn pair(pid: u16, selected: Candidate) -> Result<String, String> {
    on_worker(|| {
        pair_with(pid, selected, refresh, |pairing| {
            let operation = pairing.PairAsync().map_err(|_| "Windows could not start Bluetooth pairing. Check Bluetooth access.")?;
            let result = wait(operation, Duration::from_secs(90)).ok_or(UNCONFIRMED)?;
            result.Status().map_err(|_| UNCONFIRMED.into())
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use Radio::{Classic, LowEnergy};

    const MINI: u16 = 0x1BB6;
    const NAME: &str = "CORSAIR K70 PRO MINI";
    const PRIVATE: &str = "private Windows ID";

    fn device(name: &str) -> Endpoint<()> {
        Endpoint { id: PRIVATE.into(), name: name.into(), paired: false, available: true, handle: () }
    }

    fn selected() -> Candidate {
        candidates(eligible(MINI).unwrap(), [(LowEnergy, device(NAME))]).unwrap().pop().unwrap()
    }

    fn reject_request(_: ()) -> Result<Status, String> {
        panic!("must never ask Windows to pair")
    }

    #[test]
    fn app_unit_tests_cannot_open_windows_devices() {
        assert!(on_worker::<()>(|| panic!("called a Windows operation")).is_err());
    }

    #[test]
    fn approved_variants_work_through_both_transports_with_a_verified_reply() {
        fn worker_data<T: Clone + Send>() {}
        worker_data::<Candidate>();
        assert_eq!(fake(NAME).name(), NAME);
        for model in pairing::MODELS {
            if !model.bluetooth {
                assert!(eligible(model.pid).is_err());
                continue;
            }
            let name = format!("Corsair {} {}", model.name.to_ascii_lowercase(), model.kind);
            let mut classic = device(&name);
            classic.id = "separate classic endpoint".into();
            let found = candidates(model, [(Classic, classic), (LowEnergy, device(&name))]).unwrap();
            assert_eq!(found.iter().map(Candidate::transport).collect::<Vec<_>>(), ["Bluetooth LE", "Bluetooth Classic"]);
            for choice in found {
                let id = choice.id.clone();
                let mut reads = 0;
                let result = pair_with(
                    model.pid,
                    choice,
                    |key| {
                        assert_eq!(key, id);
                        reads += 1;
                        Some(Endpoint { id: id.clone(), paired: reads == 2, ..device(&name) })
                    },
                    |()| Ok(Status::Paired),
                )
                .unwrap();
                assert_eq!(reads, 2);
                assert!(result.contains(&name));
                assert!(!result.contains(&id));
            }
        }
        assert!(eligible(0xFFFF).is_err());
    }

    #[test]
    fn names_keep_variants_and_reject_unrelated_devices_and_untrusted_text() {
        let find = |pid, name| candidates(eligible(pid).unwrap(), [(Classic, device(name))]).is_ok();
        assert!(find(0x2B10, "K65+ Keyboard (BT)"));
        assert!(find(0x2B21, "VANGUARD AIR 99"));
        assert!(!find(0x1B80, "Dark Core Pro SE"));
        assert!(!find(0x1BF1, "M75 AIR"));
        assert!(!find(0x0A62, "Virtuoso SE"));
        for name in [
            "K70",
            "K70 CORE TKL",
            "K70 PRO MINI Mouse",
            "K70 PRO MINI 2",
            "K70 PRO MINI\u{202E}",
            "k70 pro mini\n",
            "K70 PRO MINI\0",
            "K70 PRO MINI",
            "K70 PRO MINI (Pair now)",
            " ",
            "",
            &" K70 PRO MINI ".repeat(20),
        ] {
            assert!(!find(MINI, name));
        }
    }

    #[test]
    fn discovery_skips_unavailable_and_bonded_endpoints_and_declines_lookalikes() {
        let model = eligible(MINI).unwrap();
        let unavailable = Endpoint { available: false, ..device(NAME) };
        let paired = Endpoint { paired: true, ..device(NAME) };
        assert!(candidates(model, [(LowEnergy, unavailable), (Classic, paired)]).is_err());
        let other = Endpoint { id: "other".into(), ..device("K70 PRO MINI WIRELESS") };
        let result = candidates(model, [(LowEnergy, device(NAME)), (LowEnergy, other)]);
        assert_eq!(result.err().as_deref(), Some(AMBIGUOUS));
    }

    #[test]
    fn never_substitutes_even_a_similarly_named_device_or_another_cable_id() {
        for input in [
            None,
            Some(device("K70 PRO MINI WIRELESS")),
            Some(Endpoint { id: "changed".into(), ..device(NAME) }),
            Some(Endpoint { available: false, ..device(NAME) }),
        ] {
            let mut first = input;
            assert_eq!(pair_with(MINI, selected(), |_| first.take(), reject_request).unwrap_err(), EXPIRED);
        }
        let mut stale = selected();
        stale.scanned -= FRESH;
        assert_eq!(pair_with(MINI, stale, |_| unreachable!(), reject_request).unwrap_err(), EXPIRED);
        assert_eq!(pair_with(0x1B6E, selected(), |_| unreachable!(), reject_request).unwrap_err(), EXPIRED);
    }

    #[test]
    fn already_paired_does_not_repair_and_confirmation_is_single_use_even_on_cancel() {
        let known = pair_with(MINI, selected(), |_| Some(Endpoint { paired: true, ..device(NAME) }), reject_request);
        assert!(known.unwrap().contains("already"));
        let one = selected();
        let cancelled = pair_with(MINI, one.clone(), |_| Some(device(NAME)), |()| Ok(Status::PairingCanceled));
        assert!(cancelled.unwrap_err().contains("cancelled"));
        assert_eq!(pair_with(MINI, one, |_| unreachable!(), reject_request).unwrap_err(), EXPIRED);
    }

    #[test]
    fn positive_windows_reply_alone_cannot_prove_the_pairing() {
        for status in [Status::Paired, Status::AlreadyPaired] {
            for after in [None, Some(device(NAME)), Some(Endpoint { id: "changed".into(), paired: true, ..device(NAME) })] {
                let mut reads = [Some(device(NAME)), after].into_iter();
                let result = pair_with(MINI, selected(), |_| reads.next().unwrap(), |()| Ok(status));
                assert_eq!(result.unwrap_err(), UNCONFIRMED);
            }
        }
    }

    #[test]
    fn failures_do_not_trigger_retries_or_disclose_endpoint_identifiers() {
        for status in [
            Status::AuthenticationTimeout,
            Status::NotReadyToPair,
            Status::AccessDenied,
            Status::ConnectionRejected,
            Status::OperationAlreadyInProgress,
            Status::TooManyConnections,
            Status::NoSupportedProfiles,
            Status::Failed,
        ] {
            let mut reads = 0;
            let result = pair_with(
                MINI,
                selected(),
                |_| {
                    reads += 1;
                    Some(device(NAME))
                },
                |()| Ok(status),
            );
            assert_eq!(reads, 1);
            assert!(!result.unwrap_err().contains(PRIVATE));
        }
    }
}
