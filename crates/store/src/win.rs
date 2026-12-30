// SPDX-License-Identifier: GPL-3.0-or-later
//! What the standard library cannot do. The only unsafe code of this crate.

use std::{
    ffi::OsString,
    fs::File,
    io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
};

use windows::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, HANDLE, HLOCAL, LocalFree, WIN32_ERROR},
        Security::{
            Authorization::{
                ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT, SetSecurityInfo,
            },
            Cryptography::ProcessPrng,
            DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION,
            PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
        },
        Storage::FileSystem::{CreateDirectoryW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW},
        System::Registry::{
            HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_SZ, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY, RegDeleteKeyValueW, RegGetValueW,
            RegSetKeyValueW,
        },
        UI::Shell::GetAllUsersProfileDirectoryW,
    },
    core::{HSTRING, PCWSTR, PWSTR},
};

/// A security descriptor that Windows allocated.
struct Security(PSECURITY_DESCRIPTOR);

impl Drop for Security {
    fn drop(&mut self) {
        // SAFETY: the only owner of memory from LocalAlloc, which is what both functions that make one use.
        unsafe { LocalFree(Some(HLOCAL(self.0.0))) };
    }
}

impl Security {
    fn from_text(text: &str) -> io::Result<Self> {
        let mut security = PSECURITY_DESCRIPTOR::default();
        // SAFETY: the text ends in zero and outlives the call. The result is used only after success.
        unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(&HSTRING::from(text), SDDL_REVISION_1, &mut security, None) }?;
        Ok(Self(security))
    }

    /// Good for as long as this descriptor.
    fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0.0,
            bInheritHandle: false.into(),
        }
    }

    /// The owner and who may do what.
    fn to_text(&self) -> io::Result<String> {
        let wanted = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
        let mut text = PWSTR::null();
        // SAFETY: a whole descriptor, and a result that is used only after success.
        unsafe { ConvertSecurityDescriptorToStringSecurityDescriptorW(self.0, SDDL_REVISION_1, wanted, &mut text, None) }?;
        // SAFETY: a text that ends in zero, allocated by the call above. It is copied before it is freed, once.
        unsafe {
            let copy = text.to_string();
            LocalFree(Some(HLOCAL(text.0.cast())));
            copy.map_err(io::Error::other)
        }
    }
}

/// `%ProgramData%`, but not from the environment: whoever starts a command as administrator can put anything there.
pub fn program_data() -> io::Result<PathBuf> {
    let mut buffer = vec![0; 32_768];
    let mut length = buffer.len() as u32;
    // SAFETY: a buffer of exactly the length that is given.
    unsafe { GetAllUsersProfileDirectoryW(Some(PWSTR(buffer.as_mut_ptr())), &mut length) }?;
    let path: Vec<u16> = buffer.into_iter().take_while(|&unit| unit != 0).collect();
    Ok(OsString::from_wide(&path).into())
}

/// A folder that has these permissions from the first moment. Fails when it exists.
pub fn create_folder(path: &Path, permissions: &str) -> io::Result<()> {
    let path = wide(path);
    let security = Security::from_text(permissions)?;
    // SAFETY: the path ends in zero, and it, the attributes and what they point to outlive the call.
    Ok(unsafe { CreateDirectoryW(PCWSTR(path.as_ptr()), Some(&security.attributes())) }?)
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

/// Publish a flushed file in the same directory before returning control to the caller.
pub fn replace_durably(from: &Path, to: &Path) -> io::Result<()> {
    let (from, to) = (wide(from), wide(to));
    let flags = MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH;
    // SAFETY: Both paths are zero terminated and their buffers outlive the synchronous call.
    Ok(unsafe { MoveFileExW(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr()), flags) }?)
}

/// Who may do what, in the words of Windows.
#[derive(Debug, PartialEq)]
pub struct Permissions {
    pub owner: String,
    /// Without the notes that Windows makes for itself.
    pub rules: String,
}

fn read(text: &str) -> Permissions {
    let (owner, rules) = text.split_once("D:").unwrap_or((text, ""));
    // P: nothing is inherited. AI and AR say how the rules got there, and nothing about them.
    let (flags, rules) = rules.split_at(rules.find('(').unwrap_or(rules.len()));
    Permissions { owner: owner.into(), rules: flags.replace("AI", "").replace("AR", "") + rules }
}

/// The owner and the permissions of what is really open, whatever its path leads to by now. The file must be open with the right to read
/// them.
pub fn permissions(file: &File) -> io::Result<Permissions> {
    let wanted = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
    let mut security = PSECURITY_DESCRIPTOR::default();
    // SAFETY: the file stays open during the call. The other results are not asked for, this one is used only after success.
    unsafe { GetSecurityInfo(HANDLE(file.as_raw_handle()), SE_FILE_OBJECT, wanted, None, None, None, None, Some(&mut security)) }.ok()?;
    Ok(read(&Security(security).to_text()?))
}

/// How Windows itself writes the rules of these permissions.
pub fn rules(permissions: &str) -> io::Result<String> {
    Ok(read(&Security::from_text(permissions)?.to_text()?).rules)
}

/// Gives a folder these rules, and everything in it what it inherits from them. The folder must be open with the right to change them.
pub fn protect(folder: &File, permissions: &str) -> io::Result<()> {
    let security = Security::from_text(permissions)?;
    let (mut is_there, mut is_default, mut rules) = (false.into(), false.into(), std::ptr::null_mut());
    // SAFETY: a whole descriptor and three results that outlive the call.
    unsafe { GetSecurityDescriptorDacl(security.0, &mut is_there, &mut rules, &mut is_default) }?;
    if !is_there.as_bool() || rules.is_null() {
        // No rules at all would let everybody do everything.
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let what = DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION;
    // SAFETY: the folder stays open during the call, and the rules are a part of the descriptor, which outlives it.
    Ok(unsafe { SetSecurityInfo(HANDLE(folder.as_raw_handle()), SE_FILE_OBJECT, what, None, None, Some(rules), None) }.ok()?)
}

/// 32 hexadecimal digits that nobody can guess and that never come twice.
pub fn random_id() -> io::Result<String> {
    let mut bytes = [0; 16];
    // SAFETY: fills exactly the slice it is given.
    if !unsafe { ProcessPrng(&mut bytes) }.as_bool() {
        return Err(io::Error::last_os_error());
    }
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Where something in the registry belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Root {
    /// Only administrators can write there.
    Machine,
    User,
    #[cfg(test)]
    Nowhere,
}

impl Root {
    fn key(self) -> HKEY {
        match self {
            Self::Machine => HKEY_LOCAL_MACHINE,
            Self::User => HKEY_CURRENT_USER,
            #[cfg(test)]
            Self::Nowhere => HKEY::default(),
        }
    }
}

fn checked(result: WIN32_ERROR) -> io::Result<()> {
    Ok(result.ok()?)
}

/// `None` if there is no such value. An error if it is no text, or longer than that.
pub fn read_text(root: Root, key: &str, name: &str, most_bytes: usize) -> io::Result<Option<String>> {
    let (key, name) = (HSTRING::from(key), HSTRING::from(name));
    let mut text = vec![0_u16; 512];
    loop {
        let mut bytes = size_of_val(text.as_slice()) as u32;
        let flags = RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY;
        // SAFETY: both names end in zero and outlive the call, and the buffer has exactly as many bytes as it says.
        let result = unsafe { RegGetValueW(root.key(), &key, &name, flags, None, Some(text.as_mut_ptr().cast()), Some(&mut bytes)) };
        if result == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if result == ERROR_MORE_DATA && (bytes as usize) <= most_bytes && size_of_val(text.as_slice()) < most_bytes {
            // Somebody may be writing a longer one at this moment.
            text.resize((bytes as usize / 2 + 256).max(text.len() * 2), 0);
            continue;
        }
        checked(result)?;
        text.truncate(bytes as usize / 2);
        while text.last() == Some(&0) {
            text.pop();
        }
        return String::from_utf16(&text).map(Some).map_err(io::Error::other);
    }
}

/// Makes the key if there is none.
pub fn write_text(root: Root, key: &str, name: &str, text: &str) -> io::Result<()> {
    let (key, name) = (HSTRING::from(key), HSTRING::from(name));
    let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let bytes = u32::try_from(size_of_val(text.as_slice())).map_err(io::Error::other)?;
    // SAFETY: both names end in zero, and the text has exactly as many bytes as it says. All outlive the call.
    checked(unsafe { RegSetKeyValueW(root.key(), &key, &name, REG_SZ.0, Some(text.as_ptr().cast()), bytes) })
}

/// Fine if there is none. The key stays, because others may keep something there as well.
pub fn delete_value(root: Root, key: &str, name: &str) -> io::Result<()> {
    // SAFETY: two names that end in zero and outlive the call.
    match unsafe { RegDeleteKeyValueW(root.key(), &HSTRING::from(key), &HSTRING::from(name)) } {
        ERROR_FILE_NOT_FOUND => Ok(()),
        result => checked(result),
    }
}

#[cfg(test)]
pub fn delete_key(root: Root, key: &str) -> io::Result<()> {
    // SAFETY: a name that ends in zero and outlives the call. This one refuses if there is another key below it.
    checked(unsafe { windows::Win32::System::Registry::RegDeleteKeyW(root.key(), &HSTRING::from(key)) })
}

#[cfg(test)]
pub fn write_number(root: Root, key: &str, name: &str, number: u32) -> io::Result<()> {
    let (key, name) = (HSTRING::from(key), HSTRING::from(name));
    let kind = windows::Win32::System::Registry::REG_DWORD.0;
    // SAFETY: both names end in zero, and the number has four bytes. All outlive the call.
    checked(unsafe { RegSetKeyValueW(root.key(), &key, &name, kind, Some((&raw const number).cast()), 4) })
}
