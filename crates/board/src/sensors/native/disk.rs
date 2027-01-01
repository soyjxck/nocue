// SPDX-License-Identifier: GPL-3.0-or-later
use crate::sensors::storage::Disk;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows::{
    Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, QueryDosDeviceW,
        },
        System::{
            IO::DeviceIoControl,
            Ioctl::{IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_PROPERTY_ID, STORAGE_PROPERTY_QUERY},
        },
    },
    core::PCWSTR,
};

fn numbers(names: &[u16]) -> Vec<u32> {
    let mut drives = Vec::new();
    for name in names.split(|&unit| unit == 0).take_while(|name| !name.is_empty()) {
        let Ok(name) = String::from_utf16(name) else { continue };
        let Some(digits) = name.strip_prefix("PhysicalDrive") else { continue };
        if digits.bytes().all(|b| b.is_ascii_digit())
            && let Ok(number) = digits.parse()
        {
            drives.push(number);
        }
    }
    drives.sort_unstable();
    drives.dedup();
    drives.truncate(32);
    drives
}

pub(in crate::sensors) fn disks() -> impl Iterator<Item = (u32, impl Disk)> {
    let mut names = vec![0; 65536];
    // SAFETY: With no name Windows lists DOS devices in this bounded, writable UTF-16 buffer.
    let len = unsafe { QueryDosDeviceW(None, Some(&mut names)) } as usize;
    numbers(names.get(..len).unwrap_or_default()).into_iter().filter_map(|number| {
        // Rebuild a fixed path from the number. No drive data access, pass-through or write rights.
        let path: Vec<_> = format!(r"\\.\PhysicalDrive{number}").encode_utf16().chain([0]).collect();
        // SAFETY: The path is terminated and borrowed for the call. This is an existing synchronous handle.
        let file = unsafe {
            CreateFileW(
                PCWSTR(path.as_ptr()),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        }
        .ok()?;
        // SAFETY: A successful CreateFileW returns a uniquely owned handle closed by CloseHandle.
        Some((number, Drive(unsafe { OwnedHandle::from_raw_handle(file.0) })))
    })
}

struct Drive(OwnedHandle);

impl Disk for Drive {
    fn query(&self, property: STORAGE_PROPERTY_ID, buf: &mut [u8]) -> Option<usize> {
        let query = STORAGE_PROPERTY_QUERY { PropertyId: property, QueryType: PropertyStandardQuery, AdditionalParameters: [0] };
        let mut bytes = 0;
        // SAFETY: Only the storage property query is issued. The synchronous handle, query and output slice live
        // through the call, and both buffer lengths are supplied in bytes.
        unsafe {
            DeviceIoControl(
                HANDLE(self.0.as_raw_handle()),
                IOCTL_STORAGE_QUERY_PROPERTY,
                Some((&raw const query).cast()),
                size_of_val(&query) as u32,
                Some(buf.as_mut_ptr().cast()),
                u32::try_from(buf.len()).ok()?,
                Some(&mut bytes),
                None,
            )
        }
        .ok()?;
        Some(bytes as usize)
    }
}

#[cfg(test)]
#[test]
fn only_bounded_unique_physical_disk_numbers_survive() {
    let names = "C:\0PhysicalDrive3\0PhysicalDrive+2\0PhysicalDrive0\0PhysicalDrive3\0PhysicalDrive4/alias\0PhysicalDrive4294967296\0\0";
    assert_eq!(numbers(&names.encode_utf16().collect::<Vec<_>>()), [0, 3]);
    let many: Vec<_> = (0..150).flat_map(|n| format!("PhysicalDrive{n}\0").encode_utf16().collect::<Vec<_>>()).collect();
    assert_eq!(numbers(&many).len(), 32);
}
