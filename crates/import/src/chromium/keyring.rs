//! The secret Chromium keeps in the system keyring (Secret Service), asked for through
//! libsecret, the library Chromium itself used for it.
//!
//! libsecret is loaded with `dlopen` the first time a profile needs its key, so the
//! browser does not link it and runs without it. The lookup matches the item Chromium
//! creates (`chrome_libsecret_os_crypt_password_v2`, attribute `application`); if the
//! keyring is locked, the keyring itself asks the user to unlock it. Nothing is guessed:
//! when the keyring has no such item, the import of the values that need it fails and
//! says so.
//!
//! KDE's KWallet is a different service with a different interface; profiles whose key
//! is there are reported as not supported.

use super::crypt::KeySource;
use crate::Error;
use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::sync::OnceLock;
use zeroize::Zeroizing;

const SONAME: &CStr = c"libsecret-1.so.0";
const RTLD_NOW: c_int = 2;
const RTLD_LOCAL: c_int = 0;
/// `SECRET_SCHEMA_DONT_MATCH_NAME`: match items by attributes only, as Chromium does.
const DONT_MATCH_NAME: c_uint = 1 << 1;
/// `SECRET_SCHEMA_ATTRIBUTE_STRING`.
const ATTRIBUTE_STRING: c_int = 0;

unsafe extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlerror() -> *mut c_char;
}

/// `SecretSchemaAttribute` (libsecret/secret-schema.h).
#[repr(C)]
struct SchemaAttribute {
    name: *const c_char,
    kind: c_int,
}

/// `SecretSchema` (libsecret/secret-schema.h): the name, flags, 32 attributes and
/// reserved fields.
#[repr(C)]
struct Schema {
    name: *const c_char,
    flags: c_uint,
    attributes: [SchemaAttribute; 32],
    reserved: c_int,
    reserved1: *mut c_void,
    reserved2: *mut c_void,
    reserved3: *mut c_void,
    reserved4: *mut c_void,
    reserved5: *mut c_void,
    reserved6: *mut c_void,
    reserved7: *mut c_void,
}

/// `GError` (glib/gerror.h).
#[repr(C)]
struct GError {
    domain: u32,
    code: c_int,
    message: *const c_char,
}

type LookupSync = unsafe extern "C" fn(
    schema: *const Schema,
    cancellable: *mut c_void,
    error: *mut *mut GError,
    ...
) -> *mut c_char;
type PasswordFree = unsafe extern "C" fn(password: *mut c_char);
type ErrorFree = unsafe extern "C" fn(error: *mut GError);

struct Api {
    lookup: LookupSync,
    free: PasswordFree,
    error_free: ErrorFree,
}

fn last_dl_error() -> String {
    // SAFETY: dlerror returns null or a NUL-terminated message owned by the C library,
    // valid until the next dl* call on this thread; it is copied at once.
    unsafe {
        let message = dlerror();
        if message.is_null() {
            "unknown error".to_owned()
        } else {
            CStr::from_ptr(message).to_string_lossy().into_owned()
        }
    }
}

fn load() -> Result<Api, String> {
    // SAFETY: the soname is NUL-terminated; loading runs libsecret's initializers, which
    // have no preconditions.
    let lib = unsafe { dlopen(SONAME.as_ptr(), RTLD_NOW | RTLD_LOCAL) };
    if lib.is_null() {
        return Err(format!(
            "cannot load {} ({}); reading the key from the system keyring needs libsecret",
            SONAME.to_string_lossy(),
            last_dl_error()
        ));
    }
    let symbol = |name: &CStr| -> Result<*mut c_void, String> {
        // SAFETY: `lib` is a live handle that is never closed; `name` is NUL-terminated.
        // dlsym also searches libsecret's dependencies (GLib, for g_error_free).
        let found = unsafe { dlsym(lib, name.as_ptr()) };
        if found.is_null() {
            Err(format!(
                "{} does not export {}",
                SONAME.to_string_lossy(),
                name.to_string_lossy()
            ))
        } else {
            Ok(found)
        }
    };
    let lookup = symbol(c"secret_password_lookup_sync")?;
    let free = symbol(c"secret_password_free")?;
    let error_free = symbol(c"g_error_free")?;
    // SAFETY: the symbols are libsecret's and GLib's functions of these names, whose C
    // signatures (libsecret/secret-password.h, glib/gerror.h) are the ones declared
    // above, and the library is never unloaded.
    unsafe {
        Ok(Api {
            lookup: std::mem::transmute::<*mut c_void, LookupSync>(lookup),
            free: std::mem::transmute::<*mut c_void, PasswordFree>(free),
            error_free: std::mem::transmute::<*mut c_void, ErrorFree>(error_free),
        })
    }
}

fn api() -> Result<&'static Api, Error> {
    static API: OnceLock<Result<Api, String>> = OnceLock::new();
    API.get_or_init(load).as_ref().map_err(|e| Error(e.clone()))
}

/// The Secret Service item Chromium stores for one browser.
pub struct Libsecret {
    /// The item's `application` attribute (`chrome`, `chromium`, `brave` ...).
    pub application: &'static str,
    /// Its label, for messages.
    pub label: &'static str,
}

impl KeySource for Libsecret {
    fn keyring_secret(&self) -> Result<Zeroizing<Vec<u8>>, Error> {
        let api = api()?;
        let application = CString::new(self.application)
            .map_err(|_| Error("invalid keyring application name".into()))?;
        let mut attributes: [SchemaAttribute; 32] = std::array::from_fn(|_| SchemaAttribute {
            name: std::ptr::null(),
            kind: ATTRIBUTE_STRING,
        });
        attributes[0] = SchemaAttribute {
            name: c"application".as_ptr(),
            kind: ATTRIBUTE_STRING,
        };
        let schema = Schema {
            name: c"chrome_libsecret_os_crypt_password_v2".as_ptr(),
            flags: DONT_MATCH_NAME,
            attributes,
            reserved: 0,
            reserved1: std::ptr::null_mut(),
            reserved2: std::ptr::null_mut(),
            reserved3: std::ptr::null_mut(),
            reserved4: std::ptr::null_mut(),
            reserved5: std::ptr::null_mut(),
            reserved6: std::ptr::null_mut(),
            reserved7: std::ptr::null_mut(),
        };
        let mut error: *mut GError = std::ptr::null_mut();
        // SAFETY: `schema` and the attribute strings outlive the call; the variadic
        // arguments are name/value pairs of NUL-terminated strings ending with NULL,
        // as secret_password_lookup_sync(3) requires; no cancellable is passed.
        let found = unsafe {
            (api.lookup)(
                &schema,
                std::ptr::null_mut(),
                &mut error,
                c"application".as_ptr(),
                application.as_ptr(),
                std::ptr::null::<c_char>(),
            )
        };
        if !error.is_null() {
            // SAFETY: a non-null error is a GError the call allocated, with a
            // NUL-terminated message or null; it is copied and then freed once.
            let message = unsafe {
                let text = if (*error).message.is_null() {
                    "unknown error".to_owned()
                } else {
                    CStr::from_ptr((*error).message)
                        .to_string_lossy()
                        .into_owned()
                };
                (api.error_free)(error);
                text
            };
            if !found.is_null() {
                // SAFETY: a password returned by the call, freed once.
                unsafe { (api.free)(found) };
            }
            return Err(Error(format!(
                "the system keyring did not give the key \"{}\": {message}",
                self.label
            )));
        }
        if found.is_null() {
            return Err(Error(format!(
                "the system keyring has no key \"{}\"; if the other browser keeps its key \
                 in KWallet, the importer cannot read it yet",
                self.label
            )));
        }
        // SAFETY: a non-null result is a NUL-terminated string owned by the caller; it is
        // copied into a buffer zeroed on drop, then wiped and freed by
        // secret_password_free.
        let secret = unsafe {
            let copy = Zeroizing::new(CStr::from_ptr(found).to_bytes().to_vec());
            (api.free)(found);
            copy
        };
        Ok(secret)
    }
}
