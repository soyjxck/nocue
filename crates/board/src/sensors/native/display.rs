// SPDX-License-Identifier: GPL-3.0-or-later
use crate::sensors::{
    gpu::MAX_CARDS,
    wddm::{Key, Probes},
};
use std::sync::Arc;
use windows::Wdk::Graphics::Direct3D::{
    D3DKMT_ADAPTER_PERFDATA, D3DKMT_ADAPTERADDRESS, D3DKMT_ADAPTERINFO, D3DKMT_CLOSEADAPTER, D3DKMT_ENUMADAPTERS2,
    D3DKMT_PHYSICAL_ADAPTER_COUNT, D3DKMT_QUERY_DEVICE_IDS, D3DKMT_QUERYADAPTERINFO, D3DKMTCloseAdapter, D3DKMTEnumAdapters2,
    D3DKMTQueryAdapterInfo, KMTQAITYPE_ADAPTERADDRESS, KMTQAITYPE_ADAPTERPERFDATA, KMTQAITYPE_PHYSICALADAPTERCOUNT,
    KMTQAITYPE_PHYSICALADAPTERDEVICEIDS, KMTQUERYADAPTERINFOTYPE,
};

struct Adapter(u32);

impl Drop for Adapter {
    fn drop(&mut self) {
        // SAFETY: Each adapter handle returned by EnumAdapters2 is closed once, after its last physical GPU probe.
        let _ = unsafe { D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: self.0 }) };
    }
}

impl Adapter {
    fn query<T>(&self, kind: KMTQUERYADAPTERINFOTYPE, data: &mut T) -> Option<()> {
        let mut request = D3DKMT_QUERYADAPTERINFO {
            hAdapter: self.0,
            Type: kind,
            pPrivateDriverData: std::ptr::from_mut(data).cast(),
            PrivateDriverDataSize: u32::try_from(size_of::<T>()).ok()?,
        };
        // SAFETY: The private calls pair each query with its documented integer-only WDK structure.
        // The handle, request and writable data remain live throughout this synchronous call.
        unsafe { D3DKMTQueryAdapterInfo(&mut request) }.ok().ok()
    }

    fn temperature(&self, physical: u32) -> Option<u32> {
        let mut data = D3DKMT_ADAPTER_PERFDATA { PhysicalAdapterIndex: physical, ..Default::default() };
        self.query(KMTQAITYPE_ADAPTERPERFDATA, &mut data)?;
        (data.PhysicalAdapterIndex == physical && data.PowerStateOverride == 1).then_some(data.Temperature)
    }

    fn probes(self, luid: (i32, u32), result: &mut Probes) {
        let mut count = D3DKMT_PHYSICAL_ADAPTER_COUNT::default();
        if self.query(KMTQAITYPE_PHYSICALADAPTERCOUNT, &mut count).is_none() || count.Count as usize > MAX_CARDS {
            return;
        }
        let mut address = D3DKMT_ADAPTERADDRESS::default();
        let pci =
            self.query(KMTQAITYPE_ADAPTERADDRESS, &mut address).map(|()| (address.BusNumber, address.DeviceNumber, address.FunctionNumber));
        let adapter = Arc::new(self);
        for physical in 0..count.Count {
            if result.len() == MAX_CARDS {
                break;
            }
            let mut ids = D3DKMT_QUERY_DEVICE_IDS { PhysicalAdapterIndex: physical, ..Default::default() };
            if adapter.query(KMTQAITYPE_PHYSICALADAPTERDEVICEIDS, &mut ids).is_none() || ids.PhysicalAdapterIndex != physical {
                continue;
            }
            let vendor = ids.DeviceIds.VendorID;
            if vendor == 0 || vendor >= 0xffff {
                continue;
            }
            let handle = adapter.clone();
            let key = Key::new(vendor, ids.DeviceIds.DeviceID, pci, luid, physical);
            result.entry(key).or_insert_with(|| Box::new(move || handle.temperature(physical)));
        }
    }
}

pub(in crate::sensors) fn adapters() -> Probes {
    let mut result = Probes::new();
    let mut list = [D3DKMT_ADAPTERINFO::default(); MAX_CARDS];
    let mut request = D3DKMT_ENUMADAPTERS2 { NumAdapters: list.len() as u32, pAdapters: list.as_mut_ptr() };
    // SAFETY: The array contains exactly NumAdapters initialized writable entries and remains live through enumeration.
    if unsafe { D3DKMTEnumAdapters2(&mut request) }.is_err() {
        return result;
    }
    for info in list.into_iter().take(request.NumAdapters as usize) {
        if info.hAdapter != 0 {
            let luid = (info.AdapterLuid.HighPart, info.AdapterLuid.LowPart);
            Adapter(info.hAdapter).probes(luid, &mut result);
        }
    }
    result
}
