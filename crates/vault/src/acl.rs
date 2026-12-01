//! Files and directories private to the user on Windows, through access control lists.
//!
//! On Unix the vault's files get mode 0600 in a directory with mode 0700. Windows has no
//! modes: a new file or directory inherits the access control list (DACL) of its parent,
//! and a directory outside the user's own profile (a `--user-data-dir` under `C:\`, for
//! example) usually lets every user of the machine read what is created in it. A
//! private directory is therefore created with a protected DACL of its own, which
//! inherits nothing from its parent and grants full control to the user and to SYSTEM
//! only; files and directories created inside inherit it, and the files the vault writes
//! get the same list of their own when they are created. An existing directory or file
//! is refused when its owner or any entry of its DACL names another account.
//!
//! SYSTEM and the Administrators group are accepted in existing entries and as owner:
//! they can read every file anyway, and administrators are outside the vault's threat
//! model (`docs/adr/0008-vault.md`). `CREATOR OWNER` is accepted too: an entry for it is
//! replaced by the creator (the user) in what is created inside.

#![allow(unsafe_code)]

use std::ffi::c_void;
use std::fs::{self, File};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::ptr;

type Handle = *mut c_void;
type Bool = i32;

#[repr(C)]
struct SecurityAttributes {
    length: u32,
    security_descriptor: *mut c_void,
    inherit_handle: Bool,
}

#[repr(C)]
struct AceHeader {
    ace_type: u8,
    ace_flags: u8,
    ace_size: u16,
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(process: Handle, access: u32, token: *mut Handle) -> Bool;
    fn GetTokenInformation(
        token: Handle,
        class: i32,
        info: *mut c_void,
        length: u32,
        returned: *mut u32,
    ) -> Bool;
    fn CreateWellKnownSid(
        kind: i32,
        domain: *const c_void,
        sid: *mut c_void,
        size: *mut u32,
    ) -> Bool;
    fn GetLengthSid(sid: *const c_void) -> u32;
    fn IsValidSid(sid: *const c_void) -> Bool;
    fn EqualSid(a: *const c_void, b: *const c_void) -> Bool;
    fn ConvertSidToStringSidW(sid: *const c_void, text: *mut *mut u16) -> Bool;
    fn InitializeAcl(acl: *mut c_void, length: u32, revision: u32) -> Bool;
    fn AddAccessAllowedAceEx(
        acl: *mut c_void,
        revision: u32,
        flags: u32,
        mask: u32,
        sid: *const c_void,
    ) -> Bool;
    fn GetAce(acl: *const c_void, index: u32, ace: *mut *mut c_void) -> Bool;
    fn InitializeSecurityDescriptor(descriptor: *mut c_void, revision: u32) -> Bool;
    fn SetSecurityDescriptorDacl(
        descriptor: *mut c_void,
        present: Bool,
        acl: *const c_void,
        defaulted: Bool,
    ) -> Bool;
    fn SetSecurityDescriptorControl(descriptor: *mut c_void, mask: u16, bits: u16) -> Bool;
    fn GetSecurityInfo(
        handle: Handle,
        object: i32,
        info: u32,
        owner: *mut *mut c_void,
        group: *mut *mut c_void,
        dacl: *mut *mut c_void,
        sacl: *mut *mut c_void,
        descriptor: *mut *mut c_void,
    ) -> u32;
    fn SetSecurityInfo(
        handle: Handle,
        object: i32,
        info: u32,
        owner: *mut c_void,
        group: *mut c_void,
        dacl: *mut c_void,
        sacl: *mut c_void,
    ) -> u32;
    fn GetNamedSecurityInfoW(
        name: *const u16,
        object: i32,
        info: u32,
        owner: *mut *mut c_void,
        group: *mut *mut c_void,
        dacl: *mut *mut c_void,
        sacl: *mut *mut c_void,
        descriptor: *mut *mut c_void,
    ) -> u32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> Handle;
    fn CloseHandle(handle: Handle) -> Bool;
    fn CreateDirectoryW(path: *const u16, attributes: *const SecurityAttributes) -> Bool;
    fn LocalFree(memory: *mut c_void) -> *mut c_void;
}

// Values from the Windows SDK headers (winnt.h, accctrl.h, securitybaseapi.h).
const TOKEN_QUERY: u32 = 0x0008;
/// `TOKEN_INFORMATION_CLASS::TokenUser`.
const TOKEN_USER: i32 = 1;
/// `WELL_KNOWN_SID_TYPE` values.
#[cfg(test)]
const WIN_WORLD_SID: i32 = 1;
const WIN_CREATOR_OWNER_SID: i32 = 3;
const WIN_LOCAL_SYSTEM_SID: i32 = 22;
const WIN_BUILTIN_ADMINISTRATORS_SID: i32 = 26;
/// `SECURITY_MAX_SID_SIZE`.
const MAX_SID_LEN: usize = 68;
const ACL_REVISION: u32 = 2;
const OBJECT_INHERIT_ACE: u32 = 0x1;
const CONTAINER_INHERIT_ACE: u32 = 0x2;
const FILE_ALL_ACCESS: u32 = 0x001F_01FF;
const SECURITY_DESCRIPTOR_REVISION: u32 = 1;
const SE_DACL_PROTECTED: u16 = 0x1000;
/// `SE_OBJECT_TYPE::SE_FILE_OBJECT`.
const SE_FILE_OBJECT: i32 = 1;
const OWNER_SECURITY_INFORMATION: u32 = 0x1;
const DACL_SECURITY_INFORMATION: u32 = 0x4;
const PROTECTED_DACL_SECURITY_INFORMATION: u32 = 0x8000_0000;
const ACCESS_ALLOWED_ACE_TYPE: u8 = 0x0;
const ACCESS_DENIED_ACE_TYPE: u8 = 0x1;
const ACCESS_ALLOWED_CALLBACK_ACE_TYPE: u8 = 0x9;
const ACCESS_DENIED_CALLBACK_ACE_TYPE: u8 = 0xA;
/// `sizeof(ACL)`: revision, padding, size, entry count, padding.
const ACL_HEADER_LEN: usize = 8;
/// Offset of the SID in `ACCESS_ALLOWED_ACE` and `ACCESS_ALLOWED_CALLBACK_ACE`: after
/// the header and the access mask.
const ACE_SID_OFFSET: usize = 8;
/// `SECURITY_DESCRIPTOR_MIN_LENGTH` on 64-bit Windows is 40 bytes.
const DESCRIPTOR_LEN: usize = 64;

/// A security identifier, in storage aligned for the API.
struct Sid(Vec<u32>);

impl Sid {
    fn as_ptr(&self) -> *const c_void {
        self.0.as_ptr().cast()
    }

    /// The account of the running process.
    fn current_user() -> io::Result<Sid> {
        let mut token: Handle = ptr::null_mut();
        // SAFETY: the pseudo handle of the current process needs no closing; `token` is
        // a valid out pointer.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(os_error("cannot open the process token"));
        }
        let result = Self::token_user(token);
        // SAFETY: `token` was opened above and is closed exactly once.
        unsafe { CloseHandle(token) };
        result
    }

    fn token_user(token: Handle) -> io::Result<Sid> {
        let mut needed = 0u32;
        // SAFETY: a null buffer of length 0 only asks for the needed length.
        unsafe { GetTokenInformation(token, TOKEN_USER, ptr::null_mut(), 0, &mut needed) };
        if needed == 0 {
            return Err(os_error("cannot read the user of the process token"));
        }
        // `TOKEN_USER` starts with a pointer; u64 storage keeps it aligned.
        let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
        // SAFETY: `buffer` holds at least `needed` bytes.
        if unsafe {
            GetTokenInformation(
                token,
                TOKEN_USER,
                buffer.as_mut_ptr().cast(),
                needed,
                &mut needed,
            )
        } == 0
        {
            return Err(os_error("cannot read the user of the process token"));
        }
        // SAFETY: `TOKEN_USER` begins with `SID_AND_ATTRIBUTES`, whose first field is
        // the pointer to the SID, which points into `buffer`.
        let sid = unsafe { *buffer.as_ptr().cast::<*const c_void>() };
        Self::copy(sid).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "the process token names no valid user",
            )
        })
    }

    /// A well-known SID of this machine (SYSTEM, Administrators, ...).
    fn well_known(kind: i32) -> io::Result<Sid> {
        let mut storage = vec![0u32; MAX_SID_LEN / 4];
        let mut size = MAX_SID_LEN as u32;
        // SAFETY: `storage` holds `size` bytes; no domain is needed for these SIDs.
        if unsafe { CreateWellKnownSid(kind, ptr::null(), storage.as_mut_ptr().cast(), &mut size) }
            == 0
        {
            return Err(os_error("cannot build a well-known security identifier"));
        }
        Ok(Sid(storage))
    }

    /// A copy of the SID at `sid`, or `None` if it is not a valid SID.
    fn copy(sid: *const c_void) -> Option<Sid> {
        // SAFETY: IsValidSid accepts any pointer to a SID structure the API returned.
        if sid.is_null() || unsafe { IsValidSid(sid) } == 0 {
            return None;
        }
        // SAFETY: a valid SID is `GetLengthSid` bytes long.
        let len = unsafe { GetLengthSid(sid) } as usize;
        if len == 0 || len > MAX_SID_LEN {
            return None;
        }
        let mut storage = vec![0u32; MAX_SID_LEN / 4];
        // SAFETY: `len` bytes are readable at `sid` and fit in `storage`.
        unsafe { ptr::copy_nonoverlapping(sid.cast::<u8>(), storage.as_mut_ptr().cast(), len) };
        Some(Sid(storage))
    }

    fn equals(&self, other: *const c_void) -> bool {
        // SAFETY: both point to valid SIDs (`other` was checked by the caller).
        unsafe { EqualSid(self.as_ptr(), other) != 0 }
    }
}

/// The SID at `sid` as text (`S-1-5-32-545`), for messages.
fn sid_text(sid: *const c_void) -> String {
    let mut text: *mut u16 = ptr::null_mut();
    // SAFETY: `sid` is a valid SID; on success `text` is a NUL-terminated string to be
    // freed with LocalFree.
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 || text.is_null() {
        return "an unknown account".into();
    }
    // SAFETY: `text` is NUL-terminated (see above) and freed exactly once.
    unsafe {
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        let result = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text.cast());
        result
    }
}

fn os_error(what: &str) -> io::Error {
    let err = io::Error::last_os_error();
    io::Error::new(err.kind(), format!("{what}: {err}"))
}

fn wide(path: &Path) -> io::Result<Vec<u16>> {
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    if wide.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} contains a NUL character", path.display()),
        ));
    }
    wide.push(0);
    Ok(wide)
}

/// Creates `dir` (and missing parents) if it does not exist; the directory itself gets
/// a protected DACL that grants full control to the user and SYSTEM, inherited by
/// everything created inside. An existing directory is left as it is; check it with
/// [`check_dir`].
///
/// # Errors
/// The directory or a parent cannot be created, or the user's identity cannot be read.
pub fn create_private_dir(dir: &Path) -> io::Result<()> {
    if fs::symlink_metadata(dir).is_ok() {
        return Ok(());
    }
    if let Some(parent) = dir.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let grantees = [Sid::current_user()?, Sid::well_known(WIN_LOCAL_SYSTEM_SID)?];
    create_dir_for(dir, &grantees)
}

/// An access control list granting full control to `grantees`, inherited by files and
/// directories created inside when `inherit` (for a directory).
fn grant_list(grantees: &[Sid], inherit: bool) -> io::Result<Vec<u32>> {
    // sizeof(ACL) plus, per entry, sizeof(ACCESS_ALLOWED_ACE) - sizeof(DWORD) + the SID.
    let mut acl_len = ACL_HEADER_LEN;
    for sid in grantees {
        // SAFETY: every `Sid` holds a valid SID.
        acl_len += ACE_SID_OFFSET + unsafe { GetLengthSid(sid.as_ptr()) } as usize;
    }
    let mut acl = vec![0u32; acl_len.div_ceil(4)];
    // SAFETY: `acl` holds at least `acl_len` bytes, DWORD-aligned as the API requires.
    if unsafe {
        InitializeAcl(
            acl.as_mut_ptr().cast(),
            (acl.len() * 4) as u32,
            ACL_REVISION,
        )
    } == 0
    {
        return Err(os_error("cannot build an access control list"));
    }
    let flags = if inherit {
        OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE
    } else {
        0
    };
    for sid in grantees {
        // SAFETY: `acl` was initialized above with room for every entry; `sid` is valid.
        if unsafe {
            AddAccessAllowedAceEx(
                acl.as_mut_ptr().cast(),
                ACL_REVISION,
                flags,
                FILE_ALL_ACCESS,
                sid.as_ptr(),
            )
        } == 0
        {
            return Err(os_error("cannot build an access control list"));
        }
    }
    Ok(acl)
}

/// Creates `dir` with a protected DACL granting full control, inherited, to `grantees`.
fn create_dir_for(dir: &Path, grantees: &[Sid]) -> io::Result<()> {
    let acl = grant_list(grantees, true)?;
    // An absolute security descriptor holds pointers; u64 storage keeps them aligned.
    let mut descriptor = [0u64; DESCRIPTOR_LEN / 8];
    let descriptor_ptr: *mut c_void = descriptor.as_mut_ptr().cast();
    // SAFETY: `descriptor` is larger than SECURITY_DESCRIPTOR_MIN_LENGTH and aligned; the
    // ACL it points to outlives every use of it below.
    let built = unsafe {
        InitializeSecurityDescriptor(descriptor_ptr, SECURITY_DESCRIPTOR_REVISION) != 0
            && SetSecurityDescriptorDacl(descriptor_ptr, 1, acl.as_ptr().cast(), 0) != 0
            && SetSecurityDescriptorControl(descriptor_ptr, SE_DACL_PROTECTED, SE_DACL_PROTECTED)
                != 0
    };
    if !built {
        return Err(os_error("cannot build a security descriptor"));
    }
    let attributes = SecurityAttributes {
        length: size_of::<SecurityAttributes>() as u32,
        security_descriptor: descriptor_ptr,
        inherit_handle: 0,
    };
    let path = wide(dir)?;
    // SAFETY: `path` is NUL-terminated and `attributes` points to the descriptor above.
    if unsafe { CreateDirectoryW(path.as_ptr(), &attributes) } == 0 {
        let err = io::Error::last_os_error();
        // Created by someone else in the meantime: checked like any existing directory.
        if err.kind() != io::ErrorKind::AlreadyExists {
            return Err(io::Error::new(
                err.kind(),
                format!("cannot create {}: {err}", dir.display()),
            ));
        }
    }
    Ok(())
}

/// Creates the file `path`, which must not exist yet, for writing, and gives it a
/// protected DACL for the user and SYSTEM before anything is written to it, as Unix
/// creates such files with mode 0600 rather than relying on the directory alone.
///
/// # Errors
/// The file exists or cannot be created, or its access control list cannot be set.
pub fn create_private_file(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    // GENERIC_WRITE, plus the rights to read and replace the access control list.
    const ACCESS: u32 = 0x4000_0000 | 0x0002_0000 | 0x0004_0000;
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .access_mode(ACCESS)
        .open(path)?;
    let acl = grant_list(
        &[Sid::current_user()?, Sid::well_known(WIN_LOCAL_SYSTEM_SID)?],
        false,
    )?;
    // SAFETY: the handle was opened with WRITE_DAC; `acl` is a valid list that outlives
    // the call.
    let status = unsafe {
        SetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            acl.as_ptr().cast_mut().cast(),
            ptr::null_mut(),
        )
    };
    if status != 0 {
        let err = io::Error::from_raw_os_error(status as i32);
        return Err(io::Error::new(
            err.kind(),
            format!("cannot make {} private to the user: {err}", path.display()),
        ));
    }
    Ok(file)
}

/// Refuses `dir` if its owner or any entry of its access control list names an account
/// other than the user, SYSTEM, Administrators or `CREATOR OWNER`.
///
/// # Errors
/// `PermissionDenied` naming the foreign account, or the error reading the list.
pub fn check_dir(dir: &Path) -> io::Result<()> {
    let path = wide(dir)?;
    let (mut owner, mut dacl, mut descriptor) = (ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
    // SAFETY: `path` is NUL-terminated; the out pointers are valid; on success
    // `descriptor` is freed with LocalFree by `check_descriptor`.
    let status = unsafe {
        GetNamedSecurityInfoW(
            path.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            &mut dacl,
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    check_descriptor(dir, status, owner, dacl, descriptor)
}

/// [`check_dir`] for an open file.
///
/// # Errors
/// As [`check_dir`].
pub fn check_file(file: &File, path: &Path) -> io::Result<()> {
    let (mut owner, mut dacl, mut descriptor) = (ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
    // SAFETY: the handle is open for reading, which includes READ_CONTROL; the out
    // pointers are valid; `descriptor` is freed by `check_descriptor`.
    let status = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            &mut dacl,
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    check_descriptor(path, status, owner, dacl, descriptor)
}

/// Checks what `GetSecurityInfo` or `GetNamedSecurityInfoW` returned and frees it.
fn check_descriptor(
    path: &Path,
    status: u32,
    owner: *mut c_void,
    dacl: *mut c_void,
    descriptor: *mut c_void,
) -> io::Result<()> {
    if status != 0 {
        let err = io::Error::from_raw_os_error(status as i32);
        return Err(io::Error::new(
            err.kind(),
            format!(
                "cannot read the access control list of {}: {err}",
                path.display()
            ),
        ));
    }
    let result = check_entries(path, owner, dacl);
    // SAFETY: `descriptor` was allocated by the API for the caller and is freed once;
    // `owner` and `dacl` point into it and are not used after this.
    unsafe { LocalFree(descriptor) };
    result
}

fn check_entries(path: &Path, owner: *const c_void, dacl: *const c_void) -> io::Result<()> {
    let allowed = [
        Sid::current_user()?,
        Sid::well_known(WIN_LOCAL_SYSTEM_SID)?,
        Sid::well_known(WIN_BUILTIN_ADMINISTRATORS_SID)?,
        Sid::well_known(WIN_CREATOR_OWNER_SID)?,
    ];
    let foreign = |sid: *const c_void| !allowed.iter().any(|a| a.equals(sid));
    let refuse = |what: String| {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "{} {what}; expected access for this user and SYSTEM only",
                path.display()
            ),
        ))
    };
    // SAFETY: a non-null owner returned by the API is a SID inside the descriptor.
    if owner.is_null() || unsafe { IsValidSid(owner) } == 0 {
        return refuse("has no valid owner".into());
    }
    if foreign(owner) {
        return refuse(format!("is owned by another account ({})", sid_text(owner)));
    }
    // A missing DACL grants everyone full access.
    if dacl.is_null() {
        return refuse("has no access control list, which lets everyone in".into());
    }
    // SAFETY: the DACL starts with an ACL header; the entry count is at offset 4.
    let count = unsafe { dacl.cast::<u8>().add(4).cast::<u16>().read_unaligned() };
    for index in 0..u32::from(count) {
        let mut ace: *mut c_void = ptr::null_mut();
        // SAFETY: `index` is below the entry count; `ace` is a valid out pointer.
        if unsafe { GetAce(dacl, index, &mut ace) } == 0 || ace.is_null() {
            return Err(os_error("cannot read an access control entry"));
        }
        // SAFETY: every entry starts with an ACE_HEADER.
        let header = unsafe { ace.cast::<AceHeader>().read_unaligned() };
        match header.ace_type {
            // Entries that only take access away do not make the file less private.
            ACCESS_DENIED_ACE_TYPE | ACCESS_DENIED_CALLBACK_ACE_TYPE => continue,
            ACCESS_ALLOWED_ACE_TYPE | ACCESS_ALLOWED_CALLBACK_ACE_TYPE
                if usize::from(header.ace_size) > ACE_SID_OFFSET =>
            {
                // SAFETY: these entry types hold the SID after the header and the mask,
                // within `ace_size`.
                let sid = unsafe { ace.cast::<u8>().add(ACE_SID_OFFSET) }.cast::<c_void>();
                // SAFETY: IsValidSid accepts any pointer into the entry.
                if unsafe { IsValidSid(sid) } == 0 {
                    return refuse("has an access control entry without a valid account".into());
                }
                if foreign(sid) {
                    return refuse(format!(
                        "is accessible to another account ({})",
                        sid_text(sid)
                    ));
                }
            }
            other => {
                return refuse(format!(
                    "has an access control entry of type {other:#04x} that cannot be checked"
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("vault-acl-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_new_private_directory_and_the_files_in_it_pass_the_check() {
        let dir = temp_dir("private");
        create_private_dir(&dir.join("inner")).unwrap();
        check_dir(&dir.join("inner")).unwrap();
        let file_path = dir.join("inner").join("file");
        create_private_file(&file_path).unwrap();
        check_file(&File::open(&file_path).unwrap(), &file_path).unwrap();
        assert!(
            create_private_file(&file_path).is_err(),
            "never replaces a file"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_existing_private_directory_is_left_as_it_is() {
        let dir = temp_dir("existing");
        create_private_dir(&dir).unwrap();
        fs::write(dir.join("kept"), b"x").unwrap();
        create_private_dir(&dir).unwrap();
        assert!(dir.join("kept").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_directory_everyone_can_access_is_refused_and_so_are_its_files() {
        let dir = temp_dir("world");
        fs::create_dir_all(&dir).unwrap();
        let open = dir.join("open");
        let grantees = [
            Sid::current_user().unwrap(),
            Sid::well_known(WIN_WORLD_SID).unwrap(),
        ];
        create_dir_for(&open, &grantees).unwrap();
        let err = check_dir(&open).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert!(err.to_string().contains("S-1-1-0"), "{err}");
        let file_path = open.join("file");
        fs::write(&file_path, b"x").unwrap();
        let err = check_file(&File::open(&file_path).unwrap(), &file_path).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        // A file created as private is private even there.
        let private = open.join("private");
        create_private_file(&private).unwrap();
        check_file(&File::open(&private).unwrap(), &private).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn paths_with_a_nul_character_are_refused() {
        assert!(create_private_dir(Path::new("a\0b")).is_err());
        assert!(check_dir(Path::new("a\0b")).is_err());
    }
}
