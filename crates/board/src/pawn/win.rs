// SPDX-License-Identifier: GPL-3.0-or-later
// PawnIO, PawnIO/include/pawnio_um.h (GPL-2.0-or-later), device path.
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
};

use windows::{
    Win32::{
        Foundation::{FILETIME, GENERIC_READ, GENERIC_WRITE, HANDLE, HLOCAL, LocalFree, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT},
        Security::{
            Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
            CheckTokenMembership, CreateWellKnownSid,
            Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash},
            PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, SECURITY_MAX_SID_SIZE, WinBuiltinAdministratorsSid,
        },
        Storage::FileSystem::{CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING},
        System::{
            IO::DeviceIoControl,
            Power::{CallNtPowerInformation, PROCESSOR_POWER_INFORMATION, ProcessorInformation},
            Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW},
            SystemInformation::{GetNativeSystemInfo, GetSystemFirmwareTable, GlobalMemoryStatusEx, MEMORYSTATUSEX, RSMB, SYSTEM_INFO},
            Threading::{CreateMutexW, GetActiveProcessorCount, GetSystemTimes, ReleaseMutex, WaitForSingleObject},
        },
    },
    core::{BOOL, w},
};

use super::{
    File,
    bus::{BusMutex, Wait},
};
use crate::sensors::CpuTimes;

pub(super) fn installed() -> bool {
    let mut kind = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: The constants are terminated, and the DWORD buffer and its size live through the read.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SYSTEM\CurrentControlSet\Services\PawnIO"),
            w!("Type"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut kind).cast()),
            Some(&mut size),
        )
    };
    result.is_ok() && kind == 1 // SERVICE_KERNEL_DRIVER
}

pub(super) fn administrator() -> bool {
    let mut buffer = [0u32; (SECURITY_MAX_SID_SIZE as usize).div_ceil(4)];
    let mut size = SECURITY_MAX_SID_SIZE;
    let sid = PSID(buffer.as_mut_ptr().cast());
    let mut member = BOOL::default();
    // SAFETY: The aligned SID buffer is large enough and only used on success. None checks the effective token.
    unsafe {
        CreateWellKnownSid(WinBuiltinAdministratorsSid, None, Some(sid), &mut size).is_ok()
            && CheckTokenMembership(None, sid, &mut member).is_ok()
            && member.as_bool()
    }
}

pub(crate) fn firmware() -> Option<Vec<u8>> {
    // SAFETY: RSMB with a null buffer is a size query for the cached SMBIOS data.
    let size = unsafe { GetSystemFirmwareTable(RSMB, 0, None) };
    if !(8..=4_194_304).contains(&size) {
        return None;
    }
    let mut table = vec![0; size as usize];
    // SAFETY: Windows gets a writable slice of the reported size. Discard a changed or truncated table.
    let actual = unsafe { GetSystemFirmwareTable(RSMB, 0, Some(&mut table)) };
    (size == actual).then_some(table)
}

pub(super) fn amd() -> bool {
    let mut vendor = [0u16; 16];
    let mut size = size_of_val(&vendor) as u32;
    // SAFETY: The string buffer has the given byte capacity. No pointer is retained by the registry.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"),
            w!("VendorIdentifier"),
            RRF_RT_REG_SZ,
            None,
            Some(vendor.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    result.is_ok() && vendor.iter().copied().take_while(|c| *c != 0).eq("AuthenticAMD".encode_utf16())
}

pub(super) fn family_model() -> (u16, u8) {
    let mut info = SYSTEM_INFO::default();
    // SAFETY: The output points to a complete SYSTEM_INFO. Read only the integer fields.
    unsafe { GetNativeSystemInfo(&mut info) };
    (info.wProcessorLevel, (info.wProcessorRevision >> 8) as u8)
}

pub(crate) struct Clock(Vec<PROCESSOR_POWER_INFORMATION>);

impl Clock {
    pub(crate) fn new() -> Option<Self> {
        // SAFETY: ALL_PROCESSOR_GROUPS requests the size for the whole machine.
        let count = unsafe { GetActiveProcessorCount(u16::MAX) };
        (1..=4096).contains(&count).then(|| Self(vec![Default::default(); count as usize]))
    }

    pub(crate) fn mhz(&mut self) -> Option<f64> {
        let bytes = u32::try_from(size_of_val(self.0.as_slice())).ok()?;
        // SAFETY: ProcessorInformation has no input and writes one fixed record per logical processor.
        // The buffer has the bounded capacity passed to Windows, which rejects a short buffer.
        let result = unsafe { CallNtPowerInformation(ProcessorInformation, None, 0, Some(self.0.as_mut_ptr().cast()), bytes) };
        result.ok().ok()?;
        let frequencies = self.0.iter().map(|core| core.CurrentMhz);
        super::average_clock(frequencies)
    }
}

pub(crate) fn sha256(bytes: &[u8]) -> Option<[u8; 32]> {
    u32::try_from(bytes.len()).ok()?;
    let mut digest = [0u8; 32];
    // SAFETY: The Windows SHA-256 pseudo-handle accepts an unkeyed hash and a 32-byte output.
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, bytes, &mut digest) }.ok().ok()?;
    Some(digest)
}

struct Driver(OwnedHandle);

pub(super) fn open() -> io::Result<Box<dyn File>> {
    // SAFETY: This is a fixed, terminated NT device path. There is no template or inherited handle.
    let raw = unsafe {
        CreateFileW(
            w!(r"\\?\GLOBALROOT\Device\PawnIO"),
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }?;
    // SAFETY: CreateFileW succeeded. OwnedHandle is now the only owner of this CloseHandle-compatible handle.
    Ok(Box::new(Driver(unsafe { OwnedHandle::from_raw_handle(raw.0) })))
}

impl File for Driver {
    fn control(&mut self, code: u32, input: &[u8], output: &mut [u8]) -> io::Result<usize> {
        let length = |n| u32::try_from(n).map_err(|_| io::ErrorKind::InvalidInput);
        let mut written = 0;
        // SAFETY: The handle is synchronous. All buffers stay borrowed for the entire call and the lengths are checked.
        unsafe {
            DeviceIoControl(
                HANDLE(self.0.as_raw_handle()),
                code,
                Some(input.as_ptr().cast()),
                length(input.len())?,
                (!output.is_empty()).then(|| output.as_mut_ptr().cast()),
                length(output.len())?,
                Some(&mut written),
                None,
            )
        }?;
        Ok(written as usize)
    }
}

struct Shared(OwnedHandle);

enum SharedName {
    Smbus,
    Pci,
    #[cfg(test)]
    Unnamed,
}

pub(super) fn bus_mutex() -> io::Result<Box<dyn BusMutex>> {
    Ok(Box::new(Shared(create_mutex(SharedName::Smbus)?)))
}

pub(super) fn pci_mutex() -> io::Result<Box<dyn BusMutex>> {
    Ok(Box::new(Shared(create_mutex(SharedName::Pci)?)))
}

fn create_mutex(name: SharedName) -> io::Result<OwnedHandle> {
    // Monitoring tools also call CreateMutex, which requests MUTEX_ALL_ACCESS (0x1F0001).
    // Grant it to Everyone (WD) even when the service creates the mutex first.
    let name = match name {
        SharedName::Smbus => w!(r"Global\Access_SMBUS.HTP.Method"),
        SharedName::Pci => w!(r"Global\Access_PCI"),
        #[cfg(test)]
        SharedName::Unnamed => windows::core::PCWSTR::null(),
    };
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: The SDDL is a terminated constant. On success Windows allocates the descriptor.
    unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(w!("D:(A;;0x001F0001;;;WD)"), SDDL_REVISION_1, &mut descriptor, None) }?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: false.into(),
    };
    // SAFETY: The descriptor is valid for creation, and CreateMutexW does not retain its pointer.
    let result = unsafe { CreateMutexW(Some(&attributes), false, name) };
    // SAFETY: This is the single LocalFree for the descriptor, even if CreateMutexW failed.
    let _ = unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
    let raw = result?;
    // SAFETY: CreateMutexW returned an owned mutex handle which is closed with CloseHandle.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw.0) })
}

impl BusMutex for Shared {
    fn wait(&self, milliseconds: u32) -> io::Result<Wait> {
        // SAFETY: The mutex remains open across this bounded, synchronous wait.
        match unsafe { WaitForSingleObject(HANDLE(self.0.as_raw_handle()), milliseconds) } {
            WAIT_OBJECT_0 => Ok(Wait::Acquired),
            WAIT_ABANDONED => Ok(Wait::Abandoned),
            WAIT_TIMEOUT => Ok(Wait::Busy),
            _ => Err(io::Error::last_os_error()),
        }
    }

    fn release(&self) {
        // SAFETY: The non-Send transaction calls this once on the owning thread with a live handle.
        let _ = unsafe { ReleaseMutex(HANDLE(self.0.as_raw_handle())) };
    }
}

pub(crate) fn cpu_times() -> Option<CpuTimes> {
    fn ticks(value: FILETIME) -> u64 {
        (u64::from(value.dwHighDateTime) << 32) | u64::from(value.dwLowDateTime)
    }
    let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    // SAFETY: Each output points to a distinct, live FILETIME.
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;
    Some(CpuTimes { idle: ticks(idle), kernel: ticks(kernel), user: ticks(user) })
}

pub(crate) fn memory_load() -> Option<u32> {
    let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: The structure size is set and the output stays borrowed until the call completes.
    unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
    Some(status.dwMemoryLoad)
}

#[cfg(test)]
#[test]
fn everyone_has_full_control_on_a_private_test_mutex() -> windows::core::Result<()> {
    use windows::Win32::{
        Security::{
            ACCESS_ALLOWED_ACE,
            Authorization::{GetSecurityInfo, SE_KERNEL_OBJECT},
            DACL_SECURITY_INFORMATION, GetAce, IsWellKnownSid, WinWorldSid,
        },
        System::Threading::MUTEX_ALL_ACCESS,
    };

    // Use an unnamed, isolated Windows object. Never open the actual system-wide bus mutex in a test.
    let mutex = create_mutex(SharedName::Unnamed)?;
    let mut sd = PSECURITY_DESCRIPTOR::default();
    let mut acl = std::ptr::null_mut();
    // SAFETY: The handle is live. The returned ACL is borrowed from the descriptor until LocalFree.
    unsafe {
        GetSecurityInfo(
            HANDLE(mutex.as_raw_handle()),
            SE_KERNEL_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&mut acl),
            None,
            Some(&mut sd),
        )
    }
    .ok()?;
    let mut ace = std::ptr::null_mut();
    // SAFETY: This DACL belongs to our new private object. Check the ACE type and size
    // before reading the mask and the inline SID of its single access-allowed entry.
    unsafe {
        assert!(!acl.is_null());
        assert_eq!((*acl).AceCount, 1);
        GetAce(acl, 0, &mut ace)?;
        let allow = ace.cast::<ACCESS_ALLOWED_ACE>();
        assert_eq!((*allow).Header.AceType, 0);
        assert!(usize::from((*allow).Header.AceSize) >= size_of::<ACCESS_ALLOWED_ACE>());
        assert_eq!((*allow).Mask, MUTEX_ALL_ACCESS.0);
        assert!(IsWellKnownSid(PSID((&raw mut (*allow).SidStart).cast()), WinWorldSid).as_bool());
        let _ = LocalFree(Some(HLOCAL(sd.0)));
    }
    Ok(())
}
