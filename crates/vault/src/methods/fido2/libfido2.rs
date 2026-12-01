//! The libfido2 backend of [`Authenticators`]: Yubico's C library (BSD-2-Clause), loaded
//! with `dlopen` the first time a security key is used.
//!
//! Why not link it: the browser is one executable for every process (renderers, GPU,
//! utility), so a link-time dependency would map libfido2 and its own dependencies
//! (libcbor, OpenSSL's libcrypto, libudev, zlib) into every process, and the browser
//! would refuse to start on a machine without them. Loaded on first use, it lives only
//! in the process that unlocks a keyring, and a missing library is reported as
//! [`MethodError::Unavailable`]. The library is never unloaded.
//!
//! `unsafe` is confined to this module. The binding declares only the functions the
//! method calls, with the signatures of `fido.h` in libfido2 1.x (soname
//! `libfido2.so.1`, whose ABI is stable within the major version). Every libfido2 object
//! is owned by a guard that frees it, and every pointer libfido2 returns is checked for
//! null before use.

#![allow(unsafe_code)]

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::fs::OpenOptions;
use std::io;
use std::ptr;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

use super::{Authenticators, Device, DeviceError, SALT_LEN, SECRET_LEN};
use crate::methods::MethodError;
use crate::prompt::TOUCH_TIMEOUT;

/// The library's soname: major version 1.
const SONAME: &CStr = c"libfido2.so.1";

// <dlfcn.h> on Linux (glibc and musl).
const RTLD_NOW: c_int = 2;
const RTLD_LOCAL: c_int = 0;

// <fido.h>, <fido/param.h>, <fido/types.h>, <fido/err.h> of libfido2 1.x.
const FIDO_DISABLE_U2F_FALLBACK: c_int = 0x02;
const COSE_ES256: c_int = -7;
const FIDO_EXT_HMAC_SECRET: c_int = 0x01;
const FIDO_OPT_OMIT: c_int = 0;
const FIDO_OPT_FALSE: c_int = 1;
const FIDO_OPT_TRUE: c_int = 2;
const FIDO_OK: c_int = 0x00;
const FIDO_ERR_UNSUPPORTED_EXTENSION: c_int = 0x16;
const FIDO_ERR_UNSUPPORTED_ALGORITHM: c_int = 0x26;
const FIDO_ERR_UNSUPPORTED_OPTION: c_int = 0x2b;
const FIDO_ERR_INVALID_OPTION: c_int = 0x2c;
const FIDO_ERR_NO_CREDENTIALS: c_int = 0x2e;
const FIDO_ERR_USER_ACTION_TIMEOUT: c_int = 0x2f;
const FIDO_ERR_PIN_INVALID: c_int = 0x31;
const FIDO_ERR_PIN_BLOCKED: c_int = 0x32;
const FIDO_ERR_PIN_AUTH_BLOCKED: c_int = 0x34;
const FIDO_ERR_PIN_REQUIRED: c_int = 0x36;
const FIDO_ERR_ACTION_TIMEOUT: c_int = 0x3a;
const FIDO_ERR_UNAUTHORIZED_PERM: c_int = 0x40;
const FIDO_ERR_TX: c_int = -1;
const FIDO_ERR_RX: c_int = -2;

/// Most devices listed at once; far more than anyone connects.
const MAX_DEVICES: usize = 16;

/// User name stored with new credentials (non-resident, so it never leaves the slot).
const USER_NAME: &CStr = c"vault keyring";

unsafe extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlerror() -> *mut c_char;
}

/// Opaque libfido2 types; only ever used behind pointers.
#[repr(C)]
struct FidoDevInfo {
    _opaque: [u8; 0],
}
#[repr(C)]
struct FidoDev {
    _opaque: [u8; 0],
}
#[repr(C)]
struct FidoCborInfo {
    _opaque: [u8; 0],
}
#[repr(C)]
struct FidoCred {
    _opaque: [u8; 0],
}
#[repr(C)]
struct FidoAssert {
    _opaque: [u8; 0],
}

/// Declares the function table and its loader.
macro_rules! api {
    ($($name:ident: fn($($arg:ty),* $(,)?) $(-> $ret:ty)?;)+) => {
        /// libfido2's functions, resolved once.
        struct Api {
            $($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)+
        }

        impl Api {
            /// Resolves every function.
            ///
            /// # Safety
            /// `lib` is a live `dlopen` handle of libfido2 1.x that is never closed.
            unsafe fn resolve(lib: *mut c_void) -> Result<Self, String> {
                Ok(Self {
                    $($name: {
                        let name = concat!(stringify!($name), "\0");
                        // SAFETY: `lib` is a live handle (caller's contract) and `name`
                        // is NUL-terminated.
                        let symbol = unsafe { dlsym(lib, name.as_ptr().cast()) };
                        if symbol.is_null() {
                            return Err(format!(
                                "{} does not export {}; libfido2 1.x is required",
                                SONAME.to_string_lossy(),
                                stringify!($name)
                            ));
                        }
                        // SAFETY: the symbol is libfido2's function of this name, whose C
                        // signature in fido.h (libfido2 1.x) is the one declared here, and
                        // the library is never unloaded.
                        unsafe {
                            std::mem::transmute::<
                                *mut c_void,
                                unsafe extern "C" fn($($arg),*) $(-> $ret)?,
                            >(symbol)
                        }
                    },)+
                })
            }
        }
    };
}

api! {
    fido_init: fn(c_int);
    fido_strerr: fn(c_int) -> *const c_char;
    fido_dev_info_new: fn(usize) -> *mut FidoDevInfo;
    fido_dev_info_free: fn(*mut *mut FidoDevInfo, usize);
    fido_dev_info_manifest: fn(*mut FidoDevInfo, usize, *mut usize) -> c_int;
    fido_dev_info_ptr: fn(*const FidoDevInfo, usize) -> *const FidoDevInfo;
    fido_dev_info_path: fn(*const FidoDevInfo) -> *const c_char;
    fido_dev_info_manufacturer_string: fn(*const FidoDevInfo) -> *const c_char;
    fido_dev_info_product_string: fn(*const FidoDevInfo) -> *const c_char;
    fido_dev_new: fn() -> *mut FidoDev;
    fido_dev_free: fn(*mut *mut FidoDev);
    fido_dev_open: fn(*mut FidoDev, *const c_char) -> c_int;
    fido_dev_close: fn(*mut FidoDev) -> c_int;
    fido_dev_set_timeout: fn(*mut FidoDev, c_int) -> c_int;
    fido_dev_is_fido2: fn(*const FidoDev) -> bool;
    fido_dev_has_pin: fn(*const FidoDev) -> bool;
    fido_dev_get_retry_count: fn(*mut FidoDev, *mut c_int) -> c_int;
    fido_dev_get_cbor_info: fn(*mut FidoDev, *mut FidoCborInfo) -> c_int;
    fido_cbor_info_new: fn() -> *mut FidoCborInfo;
    fido_cbor_info_free: fn(*mut *mut FidoCborInfo);
    fido_cbor_info_extensions_ptr: fn(*const FidoCborInfo) -> *mut *mut c_char;
    fido_cbor_info_extensions_len: fn(*const FidoCborInfo) -> usize;
    fido_cred_new: fn() -> *mut FidoCred;
    fido_cred_free: fn(*mut *mut FidoCred);
    fido_cred_set_type: fn(*mut FidoCred, c_int) -> c_int;
    fido_cred_set_clientdata_hash: fn(*mut FidoCred, *const u8, usize) -> c_int;
    fido_cred_set_rp: fn(*mut FidoCred, *const c_char, *const c_char) -> c_int;
    fido_cred_set_user: fn(
        *mut FidoCred,
        *const u8,
        usize,
        *const c_char,
        *const c_char,
        *const c_char,
    ) -> c_int;
    fido_cred_set_extensions: fn(*mut FidoCred, c_int) -> c_int;
    fido_cred_set_rk: fn(*mut FidoCred, c_int) -> c_int;
    fido_cred_id_ptr: fn(*const FidoCred) -> *const u8;
    fido_cred_id_len: fn(*const FidoCred) -> usize;
    fido_dev_make_cred: fn(*mut FidoDev, *mut FidoCred, *const c_char) -> c_int;
    fido_assert_new: fn() -> *mut FidoAssert;
    fido_assert_free: fn(*mut *mut FidoAssert);
    fido_assert_set_clientdata_hash: fn(*mut FidoAssert, *const u8, usize) -> c_int;
    fido_assert_set_rp: fn(*mut FidoAssert, *const c_char) -> c_int;
    fido_assert_allow_cred: fn(*mut FidoAssert, *const u8, usize) -> c_int;
    fido_assert_set_extensions: fn(*mut FidoAssert, c_int) -> c_int;
    fido_assert_set_hmac_salt: fn(*mut FidoAssert, *const u8, usize) -> c_int;
    fido_assert_set_up: fn(*mut FidoAssert, c_int) -> c_int;
    fido_assert_set_uv: fn(*mut FidoAssert, c_int) -> c_int;
    fido_assert_count: fn(*const FidoAssert) -> usize;
    fido_assert_hmac_secret_ptr: fn(*const FidoAssert, usize) -> *const u8;
    fido_assert_hmac_secret_len: fn(*const FidoAssert, usize) -> usize;
    fido_dev_get_assert: fn(*mut FidoDev, *mut FidoAssert, *const c_char) -> c_int;
}

/// The loaded library, or why it could not be loaded.
fn api() -> Result<&'static Api, MethodError> {
    static API: OnceLock<Result<Api, String>> = OnceLock::new();
    API.get_or_init(load)
        .as_ref()
        .map_err(|detail| MethodError::Unavailable(detail.clone()))
}

fn load() -> Result<Api, String> {
    // SAFETY: the soname is NUL-terminated; loading runs libfido2's initializers, which
    // have no preconditions.
    let lib = unsafe { dlopen(SONAME.as_ptr(), RTLD_NOW | RTLD_LOCAL) };
    if lib.is_null() {
        // SAFETY: dlerror returns null or a NUL-terminated message owned by the C
        // library, valid until the next dl* call on this thread; it is copied at once.
        let reason = unsafe {
            let message = dlerror();
            if message.is_null() {
                "unknown error".to_owned()
            } else {
                CStr::from_ptr(message).to_string_lossy().into_owned()
            }
        };
        return Err(format!(
            "cannot load {} ({reason}); security keys need libfido2 1.x installed \
             (Arch: pacman -S libfido2)",
            SONAME.to_string_lossy()
        ));
    }
    // SAFETY: `lib` was just returned by dlopen and is never closed.
    let api = unsafe { Api::resolve(lib) }?;
    // SAFETY: called once (inside OnceLock), before any other libfido2 function, as
    // fido_init(3) requires. U2F fallback is disabled: `hmac-secret` needs CTAP2.
    unsafe { (api.fido_init)(FIDO_DISABLE_U2F_FALLBACK) };
    Ok(api)
}

/// libfido2's description of an error code.
fn describe(api: &Api, rc: c_int) -> String {
    // SAFETY: fido_strerr returns a pointer to a static NUL-terminated string for any
    // code (an "unknown" string for codes it does not know).
    let text = unsafe { (api.fido_strerr)(rc) };
    if text.is_null() {
        return format!("libfido2 error {rc}");
    }
    // SAFETY: checked non-null above; static string.
    let text = unsafe { CStr::from_ptr(text) }.to_string_lossy();
    format!("{text} (libfido2 error {rc})")
}

/// Maps a libfido2 result. `started` tells a read timeout (the user did not touch the
/// key) apart from a device that went away, which libfido2 both reports as a receive
/// error.
fn check(api: &Api, rc: c_int, started: Instant) -> Result<(), DeviceError> {
    match rc {
        FIDO_OK => Ok(()),
        FIDO_ERR_NO_CREDENTIALS => Err(DeviceError::NoCredential),
        FIDO_ERR_PIN_INVALID => Err(DeviceError::PinInvalid),
        FIDO_ERR_PIN_BLOCKED => Err(DeviceError::PinBlocked),
        FIDO_ERR_PIN_AUTH_BLOCKED => Err(DeviceError::PinAuthBlocked),
        FIDO_ERR_PIN_REQUIRED | FIDO_ERR_UNAUTHORIZED_PERM => Err(DeviceError::PinRequired),
        FIDO_ERR_USER_ACTION_TIMEOUT | FIDO_ERR_ACTION_TIMEOUT => Err(DeviceError::Timeout),
        FIDO_ERR_UNSUPPORTED_EXTENSION
        | FIDO_ERR_UNSUPPORTED_ALGORITHM
        | FIDO_ERR_UNSUPPORTED_OPTION => Err(DeviceError::Unsupported(describe(api, rc))),
        FIDO_ERR_TX | FIDO_ERR_RX => {
            if started.elapsed() + Duration::from_secs(1) >= TOUCH_TIMEOUT {
                Err(DeviceError::Timeout)
            } else {
                Err(DeviceError::Disconnected(describe(api, rc)))
            }
        }
        _ => Err(DeviceError::Failed(describe(api, rc))),
    }
}

/// Checks the result of a setter, which fails only for invalid arguments.
fn set(api: &Api, rc: c_int, what: &str) -> Result<(), DeviceError> {
    if rc == FIDO_OK {
        Ok(())
    } else {
        Err(DeviceError::Failed(format!(
            "cannot set {what}: {}",
            describe(api, rc)
        )))
    }
}

/// An owned, possibly open `fido_dev_t`.
struct Dev {
    api: &'static Api,
    ptr: *mut FidoDev,
    open: bool,
}

impl Dev {
    /// Opens the device at `path` with [`TOUCH_TIMEOUT`] for every request.
    fn open(api: &'static Api, path: &str) -> Result<Self, DeviceError> {
        let c_path = CString::new(path)
            .map_err(|_| DeviceError::Failed(format!("device path {path:?} contains NUL")))?;
        // SAFETY: no preconditions; returns null on allocation failure.
        let ptr = unsafe { (api.fido_dev_new)() };
        if ptr.is_null() {
            return Err(DeviceError::Failed("fido_dev_new: out of memory".into()));
        }
        let mut dev = Self {
            api,
            ptr,
            open: false,
        };
        // SAFETY: `ptr` is a fresh fido_dev_t and `c_path` a NUL-terminated path that
        // outlives the call.
        let rc = unsafe { (api.fido_dev_open)(dev.ptr, c_path.as_ptr()) };
        if rc != FIDO_OK {
            return Err(DeviceError::Disconnected(format!(
                "cannot open {path}: {}",
                describe(api, rc)
            )));
        }
        dev.open = true;
        let timeout_ms = c_int::try_from(TOUCH_TIMEOUT.as_millis()).unwrap_or(c_int::MAX);
        // SAFETY: `dev.ptr` is an open device.
        let rc = unsafe { (api.fido_dev_set_timeout)(dev.ptr, timeout_ms) };
        set(api, rc, "the device timeout")?;
        Ok(dev)
    }
}

impl Drop for Dev {
    fn drop(&mut self) {
        // SAFETY: `ptr` came from fido_dev_new and is closed (if open) and freed exactly
        // once, here. A failed close leaves nothing to recover.
        unsafe {
            if self.open {
                (self.api.fido_dev_close)(self.ptr);
            }
            (self.api.fido_dev_free)(&mut self.ptr);
        }
    }
}

/// Defines an owned libfido2 object with its constructor and destructor.
macro_rules! owned {
    ($name:ident, $ty:ty, $new:ident, $free:ident) => {
        struct $name {
            api: &'static Api,
            ptr: *mut $ty,
        }

        impl $name {
            fn new(api: &'static Api) -> Result<Self, DeviceError> {
                // SAFETY: no preconditions; returns null on allocation failure.
                let ptr = unsafe { (api.$new)() };
                if ptr.is_null() {
                    return Err(DeviceError::Failed(
                        concat!(stringify!($new), ": out of memory").into(),
                    ));
                }
                Ok(Self { api, ptr })
            }
        }

        impl Drop for $name {
            fn drop(&mut self) {
                // SAFETY: `ptr` came from the matching constructor and is freed exactly
                // once, here.
                unsafe { (self.api.$free)(&mut self.ptr) };
            }
        }
    };
}

owned!(
    CborInfo,
    FidoCborInfo,
    fido_cbor_info_new,
    fido_cbor_info_free
);
owned!(Cred, FidoCred, fido_cred_new, fido_cred_free);
owned!(Assert, FidoAssert, fido_assert_new, fido_assert_free);

/// An owned device list from `fido_dev_info_new`.
struct DevInfoList {
    api: &'static Api,
    ptr: *mut FidoDevInfo,
    capacity: usize,
}

impl Drop for DevInfoList {
    fn drop(&mut self) {
        // SAFETY: `ptr` came from fido_dev_info_new(capacity) and is freed once, here.
        unsafe { (self.api.fido_dev_info_free)(&mut self.ptr, self.capacity) };
    }
}

/// Copies a C string owned by libfido2, or returns `None` for null.
///
/// # Safety
/// `text` is null or a NUL-terminated string valid for the duration of the call.
unsafe fn owned_string(text: *const c_char) -> Option<String> {
    if text.is_null() {
        None
    } else {
        // SAFETY: non-null and NUL-terminated (caller's contract).
        Some(
            unsafe { CStr::from_ptr(text) }
                .to_string_lossy()
                .into_owned(),
        )
    }
}

/// A random client-data hash. Nothing verifies the attestation or the assertion
/// signature (only the `hmac-secret` output is used), but CTAP requires the field.
fn client_data_hash() -> Result<[u8; 32], DeviceError> {
    let mut hash = [0u8; 32];
    getrandom::fill(&mut hash)
        .map_err(|err| DeviceError::Failed(format!("cannot read random bytes: {err}")))?;
    Ok(hash)
}

/// The PIN as a NUL-terminated buffer that is zeroed on drop.
fn c_pin(pin: &str) -> Result<Zeroizing<Vec<u8>>, DeviceError> {
    if pin.as_bytes().contains(&0) {
        return Err(DeviceError::Failed(
            "the PIN contains a NUL character".into(),
        ));
    }
    let mut out = Zeroizing::new(Vec::with_capacity(pin.len() + 1));
    out.extend_from_slice(pin.as_bytes());
    out.push(0);
    Ok(out)
}

fn rp(rp_id: &str) -> Result<CString, DeviceError> {
    CString::new(rp_id).map_err(|_| DeviceError::Failed("relying-party id contains NUL".into()))
}

/// Opens `path` and reads what the method needs to know about the device.
fn device(api: &'static Api, path: &str, name: String) -> Result<Device, DeviceError> {
    let dev = Dev::open(api, path)?;
    // SAFETY: `dev.ptr` is open; these read flags libfido2 cached when opening.
    let (fido2, has_pin) = unsafe {
        (
            (api.fido_dev_is_fido2)(dev.ptr),
            (api.fido_dev_has_pin)(dev.ptr),
        )
    };
    if !fido2 {
        return Ok(Device {
            path: path.to_owned(),
            name,
            hmac_secret: false,
            has_pin: false,
        });
    }
    let info = CborInfo::new(api)?;
    // SAFETY: both pointers are live objects owned by guards.
    let rc = unsafe { (api.fido_dev_get_cbor_info)(dev.ptr, info.ptr) };
    check(api, rc, Instant::now())?;
    // SAFETY: `info.ptr` is live; the array has `len` entries, each a NUL-terminated
    // string owned by `info`, read before `info` is dropped.
    let hmac_secret = unsafe {
        let names = (api.fido_cbor_info_extensions_ptr)(info.ptr);
        let len = (api.fido_cbor_info_extensions_len)(info.ptr);
        !names.is_null()
            && (0..len).any(|i| {
                let name = *names.add(i);
                !name.is_null() && CStr::from_ptr(name).to_bytes() == b"hmac-secret"
            })
    };
    Ok(Device {
        path: path.to_owned(),
        name,
        hmac_secret,
        has_pin,
    })
}

/// The system's security keys through libfido2.
pub(crate) struct Libfido2;

impl Authenticators for Libfido2 {
    fn devices(&mut self) -> Result<Vec<Device>, MethodError> {
        let api = api()?;
        // SAFETY: no preconditions; returns null on allocation failure.
        let ptr = unsafe { (api.fido_dev_info_new)(MAX_DEVICES) };
        if ptr.is_null() {
            return Err(MethodError::Failed(
                "fido_dev_info_new: out of memory".into(),
            ));
        }
        let list = DevInfoList {
            api,
            ptr,
            capacity: MAX_DEVICES,
        };
        let mut found = 0usize;
        // SAFETY: `list.ptr` has room for `capacity` entries; `found` is a valid out
        // pointer.
        let rc = unsafe { (api.fido_dev_info_manifest)(list.ptr, list.capacity, &mut found) };
        if rc != FIDO_OK {
            return Err(MethodError::Failed(format!(
                "cannot list security keys: {}",
                describe(api, rc)
            )));
        }
        let mut devices = Vec::new();
        let mut denied = Vec::new();
        for index in 0..found.min(list.capacity) {
            // SAFETY: `index` < number of entries filled by the manifest; the returned
            // strings are owned by the list and copied before it is dropped.
            let (path, manufacturer, product) = unsafe {
                let info = (api.fido_dev_info_ptr)(list.ptr, index);
                if info.is_null() {
                    continue;
                }
                (
                    owned_string((api.fido_dev_info_path)(info)),
                    owned_string((api.fido_dev_info_manufacturer_string)(info)),
                    owned_string((api.fido_dev_info_product_string)(info)),
                )
            };
            let Some(path) = path else { continue };
            // Checked here so that a permission problem is named as such instead of
            // surfacing as a generic libfido2 open error.
            match OpenOptions::new().read(true).write(true).open(&path) {
                Ok(_) => {}
                Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
                    denied.push(path);
                    continue;
                }
                // Unplugged between listing and opening.
                Err(_) => continue,
            }
            let name = match (manufacturer, product) {
                (Some(m), Some(p)) if !p.starts_with(&m) => format!("{m} {p} ({path})"),
                (_, Some(p)) => format!("{p} ({path})"),
                _ => path.clone(),
            };
            match device(api, &path, name.clone()) {
                Ok(device) => devices.push(device),
                // Listed but not usable (a U2F-only key, or it went away): offered with
                // no capabilities, so enrolling names the problem.
                Err(_) => devices.push(Device {
                    path,
                    name,
                    hmac_secret: false,
                    has_pin: false,
                }),
            }
        }
        if devices.is_empty() && !denied.is_empty() {
            return Err(MethodError::Unavailable(format!(
                "no access to {}: the logged-in user gets access to security keys through \
                 systemd's udev rules (60-fido-id.rules tags FIDO devices, 70-uaccess.rules \
                 grants the active local session access); log in at the machine itself and \
                 reconnect the key",
                denied.join(", ")
            )));
        }
        Ok(devices)
    }

    fn wait(&mut self, duration: Duration) {
        std::thread::sleep(duration);
    }

    fn pin_retries(&mut self, device: &Device) -> Result<u32, DeviceError> {
        let api = api().map_err(|err| DeviceError::Failed(err.to_string()))?;
        let dev = Dev::open(api, &device.path)?;
        let mut retries: c_int = 0;
        // SAFETY: `dev.ptr` is open and `retries` a valid out pointer.
        let rc = unsafe { (api.fido_dev_get_retry_count)(dev.ptr, &mut retries) };
        check(api, rc, Instant::now())?;
        u32::try_from(retries)
            .map_err(|_| DeviceError::Failed(format!("the key reported {retries} PIN retries")))
    }

    fn make_credential(
        &mut self,
        device: &Device,
        rp_id: &str,
        user_id: &[u8],
        pin: Option<&str>,
    ) -> Result<Vec<u8>, DeviceError> {
        let api = api().map_err(|err| DeviceError::Failed(err.to_string()))?;
        let dev = Dev::open(api, &device.path)?;
        let cred = Cred::new(api)?;
        let hash = client_data_hash()?;
        let rp_id = rp(rp_id)?;
        let pin = pin.map(c_pin).transpose()?;
        let pin_ptr = pin
            .as_ref()
            .map_or(ptr::null(), |pin| pin.as_ptr().cast::<c_char>());
        // SAFETY: every pointer is to a live object or buffer that outlives the call;
        // lengths match their buffers; libfido2 copies what it keeps.
        unsafe {
            set(
                api,
                (api.fido_cred_set_type)(cred.ptr, COSE_ES256),
                "the credential type",
            )?;
            set(
                api,
                (api.fido_cred_set_clientdata_hash)(cred.ptr, hash.as_ptr(), hash.len()),
                "the client data hash",
            )?;
            set(
                api,
                (api.fido_cred_set_rp)(cred.ptr, rp_id.as_ptr(), rp_id.as_ptr()),
                "the relying party",
            )?;
            set(
                api,
                (api.fido_cred_set_user)(
                    cred.ptr,
                    user_id.as_ptr(),
                    user_id.len(),
                    USER_NAME.as_ptr(),
                    ptr::null(),
                    ptr::null(),
                ),
                "the user",
            )?;
            set(
                api,
                (api.fido_cred_set_extensions)(cred.ptr, FIDO_EXT_HMAC_SECRET),
                "the hmac-secret extension",
            )?;
            set(
                api,
                (api.fido_cred_set_rk)(cred.ptr, FIDO_OPT_FALSE),
                "rk=false",
            )?;
        }
        let started = Instant::now();
        // SAFETY: `dev` is open, `cred` live, `pin_ptr` null or a NUL-terminated buffer
        // that outlives the call.
        let rc = unsafe { (api.fido_dev_make_cred)(dev.ptr, cred.ptr, pin_ptr) };
        check(api, rc, started)?;
        // SAFETY: after a successful make_cred, the id pointer is null or points to
        // `len` bytes owned by `cred`, copied before `cred` is dropped.
        let id = unsafe {
            let ptr = (api.fido_cred_id_ptr)(cred.ptr);
            let len = (api.fido_cred_id_len)(cred.ptr);
            if ptr.is_null() || len == 0 {
                return Err(DeviceError::Failed(
                    "the key returned no credential id".into(),
                ));
            }
            std::slice::from_raw_parts(ptr, len).to_vec()
        };
        Ok(id)
    }

    fn has_credential(
        &mut self,
        device: &Device,
        rp_id: &str,
        credential: &[u8],
    ) -> Result<bool, DeviceError> {
        let api = api().map_err(|err| DeviceError::Failed(err.to_string()))?;
        let dev = Dev::open(api, &device.path)?;
        let assert = Assert::new(api)?;
        let hash = client_data_hash()?;
        let rp_id = rp(rp_id)?;
        // SAFETY: live objects and buffers that outlive each call; lengths match.
        unsafe {
            prepare_assert(api, &assert, &hash, &rp_id, credential)?;
            // No user presence and no extension: the key answers without a touch and
            // releases no secret.
            set(
                api,
                (api.fido_assert_set_up)(assert.ptr, FIDO_OPT_FALSE),
                "up=false",
            )?;
        }
        let started = Instant::now();
        // SAFETY: `dev` open, `assert` live, no PIN.
        let rc = unsafe { (api.fido_dev_get_assert)(dev.ptr, assert.ptr, ptr::null()) };
        match rc {
            FIDO_OK => Ok(true),
            FIDO_ERR_NO_CREDENTIALS => Ok(false),
            // CTAP 2.0 keys may not accept up=false; the request with a touch tells.
            FIDO_ERR_UNSUPPORTED_OPTION | FIDO_ERR_INVALID_OPTION => Ok(true),
            other => check(api, other, started).map(|()| true),
        }
    }

    fn hmac_secret(
        &mut self,
        device: &Device,
        rp_id: &str,
        credential: &[u8],
        salt: &[u8; SALT_LEN],
        pin: Option<&str>,
    ) -> Result<Zeroizing<[u8; SECRET_LEN]>, DeviceError> {
        let api = api().map_err(|err| DeviceError::Failed(err.to_string()))?;
        let dev = Dev::open(api, &device.path)?;
        let assert = Assert::new(api)?;
        let hash = client_data_hash()?;
        let rp_id = rp(rp_id)?;
        let pin = pin.map(c_pin).transpose()?;
        let pin_ptr = pin
            .as_ref()
            .map_or(ptr::null(), |pin| pin.as_ptr().cast::<c_char>());
        // SAFETY: live objects and buffers that outlive each call; lengths match.
        unsafe {
            prepare_assert(api, &assert, &hash, &rp_id, credential)?;
            set(
                api,
                (api.fido_assert_set_extensions)(assert.ptr, FIDO_EXT_HMAC_SECRET),
                "the hmac-secret extension",
            )?;
            set(
                api,
                (api.fido_assert_set_hmac_salt)(assert.ptr, salt.as_ptr(), salt.len()),
                "the hmac-secret salt",
            )?;
            set(
                api,
                (api.fido_assert_set_up)(assert.ptr, FIDO_OPT_TRUE),
                "up=true",
            )?;
        }
        let started = Instant::now();
        // SAFETY: `dev` open, `assert` live, `pin_ptr` null or NUL-terminated and alive.
        let rc = unsafe { (api.fido_dev_get_assert)(dev.ptr, assert.ptr, pin_ptr) };
        check(api, rc, started)?;
        let mut secret = Zeroizing::new([0u8; SECRET_LEN]);
        // SAFETY: after a successful get_assert, statement 0 exists if count > 0, and its
        // hmac-secret pointer is null or points to `len` bytes owned by `assert`.
        unsafe {
            if (api.fido_assert_count)(assert.ptr) == 0 {
                return Err(DeviceError::Failed("the key returned no assertion".into()));
            }
            let ptr = (api.fido_assert_hmac_secret_ptr)(assert.ptr, 0);
            let len = (api.fido_assert_hmac_secret_len)(assert.ptr, 0);
            if ptr.is_null() || len != SECRET_LEN {
                return Err(DeviceError::Unsupported(format!(
                    "the key returned {len} bytes of hmac-secret output, expected {SECRET_LEN}"
                )));
            }
            secret.copy_from_slice(std::slice::from_raw_parts(ptr, len));
        }
        Ok(secret)
    }
}

/// Sets the fields every assertion here shares: client data hash, relying party, the
/// one allowed credential, and no built-in user verification (the PIN, when given, is
/// the only verification, so the secret is the one enrolment derived).
///
/// # Safety
/// `assert` is live; the buffers outlive the call.
unsafe fn prepare_assert(
    api: &Api,
    assert: &Assert,
    hash: &[u8; 32],
    rp_id: &CStr,
    credential: &[u8],
) -> Result<(), DeviceError> {
    // SAFETY: caller's contract; lengths match their buffers.
    unsafe {
        set(
            api,
            (api.fido_assert_set_clientdata_hash)(assert.ptr, hash.as_ptr(), hash.len()),
            "the client data hash",
        )?;
        set(
            api,
            (api.fido_assert_set_rp)(assert.ptr, rp_id.as_ptr()),
            "the relying party",
        )?;
        set(
            api,
            (api.fido_assert_allow_cred)(assert.ptr, credential.as_ptr(), credential.len()),
            "the credential",
        )?;
        set(
            api,
            (api.fido_assert_set_uv)(assert.ptr, FIDO_OPT_OMIT),
            "uv",
        )?;
    }
    Ok(())
}
