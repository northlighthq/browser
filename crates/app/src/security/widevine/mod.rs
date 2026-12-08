//! The Widevine CDM: which one may be loaded into the browser's processes, and the check
//! the browser makes before CEF starts on a libcef without the project's patch.
//!
//! Chromium as CEF 158 builds it (`enable_widevine=true`) reads, at every start and
//! whatever the settings, the hint file `<profile>/WidevineCdm/latest-component-updated-
//! widevine-cdm` that the component updater writes. The library in the directory it
//! names, inside the profile or anywhere else, is mapped into the zygotes, every
//! renderer, the GPU process, the storage service and the CDM service before their
//! sandbox starts (`content::PreSandboxInit` loads every registered CDM). A program
//! running as the user can therefore plant a hint, or replace the library inside the
//! profile, and run its code in those processes at every normal start, without an
//! environment variable or anything the user would see (`docs/security/threat-model.md`,
//! ADR 0078).
//!
//! The fix lives in libcef (`patches/cef/optional-components.patch`): it ignores the hint
//! unless the browser passes `--allow-widevine-cdm`, and then loads only a library whose
//! bytes Google signed, from a sealed in-memory copy of the bytes it checked. What Google
//! signs is `_metadata/verified_contents.json` in the CDM's directory, which the
//! component updater unpacks from the CRX: SHA-256 tree hashes of each file, signed
//! twice, with the Widevine component's own publisher key (whose SHA-256 is Chromium's
//! `kWidevineSha2Hash`, the hash the component updater checks the CRX against) and with
//! the Chrome Web Store key Chromium checks extension contents against
//! (`extensions::kWebstoreSignaturesPublicKey`). Both keys are compiled in; both
//! signatures must hold. A user's program cannot forge either, so it gains nothing by
//! writing the profile: a new CDM version from Google needs no change here.
//!
//! On a libcef without the patch, [`check_profile`] is a tripwire: before CEF starts it
//! sets aside a hint the user did not ask for (Widevine off) and one naming a library
//! Google did not sign (Widevine on), and says so. Chromium reads the hint and the
//! library again later, by path: whoever writes the profile between this check and that
//! read still wins. Only the libcef patch closes the hole.
//!
//! Everything but [`check_profile`] is pure.

use std::path::{Component as PathPart, Path, PathBuf};

use base64::Engine;
use ring::signature::{
    RSA_PKCS1_1024_8192_SHA256_FOR_LEGACY_USE_ONLY, RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey,
    VerificationAlgorithm,
};

/// The Widevine CDM component's CRX id (`widevine_cdm_component_installer.cc`).
pub const WIDEVINE_ID: &str = "oimompecagnajdejgnnjijobebaeigek";

/// The CDM's directory in the profile (`kWidevineCdmBaseDirectory`), holding one
/// directory per version and the hint file.
pub const CDM_DIR: &str = "WidevineCdm";

/// The hint file in [`CDM_DIR`]: JSON naming the directory of the CDM to load
/// (`chrome/common/media/component_widevine_cdm_hint_file_linux.cc`).
pub const HINT_FILE: &str = "latest-component-updated-widevine-cdm";

/// What a hint set aside is renamed to, next to where it was; kept for the user to look
/// at, never read by Chromium.
pub const SET_ASIDE: &str = "latest-component-updated-widevine-cdm.refused";

/// The library inside a CDM directory, as the signed metadata names it
/// (`media::GetPlatformSpecificDirectory`).
#[cfg(target_arch = "aarch64")]
pub const LIBRARY: &str = "_platform_specific/linux_arm64/libwidevinecdm.so";
#[cfg(not(target_arch = "aarch64"))]
pub const LIBRARY: &str = "_platform_specific/linux_x64/libwidevinecdm.so";

/// The signed metadata inside a CDM directory.
pub const METADATA: &str = "_metadata/verified_contents.json";

/// Largest library read (the CDM 4.10 is 21 MB).
pub const MAX_LIBRARY: u64 = 256 * 1024 * 1024;
/// Largest metadata or hint file read (both are under 2 KB).
pub const MAX_METADATA: u64 = 1024 * 1024;

/// Block size of the tree hashes (`block_size` and `hash_block_size` in the metadata;
/// Chromium accepts no other).
const BLOCK: usize = 4096;
/// Hashes per parent node of the tree: a block's worth of SHA-256 digests.
const BRANCH: usize = BLOCK / 32;

/// The Widevine component's publisher key (SubjectPublicKeyInfo, 1024-bit RSA), as its
/// CRX carries it. Its SHA-256 is `kWidevineSha2Hash`
/// (`chrome/browser/component_updater/widevine_cdm_component_installer.cc`), from
/// which the component's id is derived.
const WIDEVINE_PUBLISHER_SPKI: [u8; 162] = [
    0x30, 0x81, 0x9f, 0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01,
    0x05, 0x00, 0x03, 0x81, 0x8d, 0x00, 0x30, 0x81, 0x89, 0x02, 0x81, 0x81, 0x00, 0xa6, 0x85, 0xef,
    0xb4, 0xd9, 0xc2, 0xcf, 0x3c, 0x05, 0x62, 0x69, 0xeb, 0xe4, 0xfd, 0xfc, 0xce, 0x0c, 0xa5, 0x27,
    0x6f, 0xfc, 0xac, 0x68, 0x07, 0x83, 0xf2, 0x5a, 0x44, 0xf6, 0x9c, 0x22, 0xad, 0x5e, 0x86, 0x60,
    0xe9, 0xbe, 0x9d, 0xa4, 0xe8, 0xef, 0x13, 0xce, 0x0a, 0x1f, 0x2e, 0x8d, 0xc4, 0x7a, 0x47, 0x28,
    0xb5, 0x9c, 0xf4, 0xea, 0xd8, 0x64, 0xc6, 0xd0, 0x2c, 0xaa, 0x74, 0x3c, 0x8e, 0xb1, 0x9d, 0x5a,
    0x44, 0xbb, 0x8c, 0x67, 0x94, 0x2a, 0x5f, 0x77, 0x49, 0xf6, 0x35, 0xe4, 0x95, 0x2d, 0x0b, 0xa8,
    0x67, 0xe8, 0xb2, 0x82, 0x29, 0x19, 0xec, 0x5f, 0xc2, 0x08, 0x1b, 0x88, 0xbb, 0xd0, 0x3a, 0x8f,
    0x50, 0xf8, 0x85, 0x93, 0xac, 0x03, 0xba, 0xdb, 0x42, 0x80, 0xcd, 0x85, 0x34, 0x53, 0xa3, 0x15,
    0xdb, 0xbd, 0x93, 0x24, 0xb4, 0xa6, 0x64, 0xf5, 0x04, 0x15, 0x8e, 0x88, 0x19, 0x02, 0x03, 0x01,
    0x00, 0x01,
];

/// The key of the Chrome Web Store's content signatures (SubjectPublicKeyInfo, 2048-bit
/// RSA), `kWebstoreSignaturesPublicKeyData` in `extensions/common/constants.cc`.
const WEBSTORE_SPKI: [u8; 294] = [
    0x30, 0x82, 0x01, 0x22, 0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01,
    0x01, 0x05, 0x00, 0x03, 0x82, 0x01, 0x0f, 0x00, 0x30, 0x82, 0x01, 0x0a, 0x02, 0x82, 0x01, 0x01,
    0x00, 0x8f, 0xfb, 0xbf, 0x5c, 0x37, 0x63, 0x94, 0x3c, 0xb0, 0xee, 0x01, 0xc4, 0xb5, 0xa6, 0x9a,
    0xb1, 0x9f, 0x46, 0x74, 0x6f, 0x16, 0x38, 0xa0, 0x32, 0x27, 0x35, 0xdd, 0xf0, 0x71, 0x6b, 0x0e,
    0xdc, 0xf6, 0x25, 0xcb, 0xb2, 0xed, 0xea, 0xfb, 0x32, 0xd5, 0xaf, 0x1e, 0x03, 0x43, 0x03, 0x46,
    0xf0, 0xa7, 0x39, 0xdb, 0x23, 0x96, 0x1d, 0x65, 0xe5, 0x78, 0x51, 0xf0, 0x84, 0xb0, 0x0e, 0x12,
    0xac, 0x0e, 0x5b, 0xdc, 0xc9, 0xd6, 0x4c, 0x7c, 0x00, 0xd5, 0xb8, 0x1b, 0x88, 0x33, 0x3e, 0x2f,
    0xda, 0xeb, 0xaa, 0xf7, 0x1a, 0x75, 0xc2, 0xae, 0x3a, 0x54, 0xde, 0x37, 0x8f, 0x10, 0xd2, 0x28,
    0xe6, 0x84, 0x79, 0x4d, 0x15, 0xb4, 0xf3, 0xbd, 0x3f, 0x56, 0xd3, 0x3c, 0x3f, 0x18, 0xab, 0xfc,
    0x2e, 0x05, 0xc0, 0x1e, 0x08, 0x31, 0xb6, 0x61, 0xd0, 0xfd, 0x9f, 0x4f, 0x3f, 0x64, 0x0d, 0x17,
    0x93, 0xbc, 0xad, 0x41, 0xc7, 0x48, 0xbe, 0x00, 0x27, 0xa8, 0x4d, 0x70, 0x42, 0x92, 0x05, 0x54,
    0xa6, 0x6d, 0xb8, 0xde, 0x56, 0x6e, 0x20, 0x49, 0x70, 0xee, 0x10, 0x3e, 0x6b, 0xd2, 0x7c, 0x31,
    0xbd, 0x1b, 0x6e, 0xa4, 0x3c, 0x46, 0x62, 0x9f, 0x08, 0x66, 0x93, 0xf9, 0x2a, 0x51, 0x31, 0xa8,
    0xdb, 0xb5, 0x9d, 0xb9, 0x0f, 0x73, 0xe8, 0xa0, 0x09, 0x32, 0x01, 0xe9, 0x7b, 0x2a, 0x8a, 0x36,
    0xa0, 0xcf, 0x17, 0xb0, 0x50, 0x70, 0x9d, 0xa2, 0xf9, 0xa4, 0x6f, 0x62, 0x4d, 0xb6, 0xc9, 0x31,
    0xfc, 0xf3, 0x08, 0x12, 0xff, 0x93, 0xbd, 0x62, 0x31, 0xd8, 0x1c, 0xea, 0x1a, 0x9e, 0xf5, 0x81,
    0x28, 0x7f, 0x75, 0x5e, 0xd2, 0x27, 0x7a, 0xc2, 0x96, 0xf5, 0x9d, 0xdb, 0x18, 0xfc, 0x76, 0xdc,
    0x46, 0xf0, 0x57, 0xc0, 0x58, 0x34, 0xc8, 0x22, 0x2d, 0x2a, 0x65, 0x75, 0xa7, 0xd9, 0x08, 0x62,
    0xcd, 0x02, 0x03, 0x01, 0x00, 0x01,
];

/// The DER header of an RSA SubjectPublicKeyInfo of a 1024-bit key, up to the
/// RSAPublicKey it wraps: the rsaEncryption algorithm and the BIT STRING.
const SPKI_1024_HEADER: [u8; 22] = [
    0x30, 0x81, 0x9f, 0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01,
    0x05, 0x00, 0x03, 0x81, 0x8d, 0x00,
];
/// The same for a 2048-bit key.
const SPKI_2048_HEADER: [u8; 24] = [
    0x30, 0x82, 0x01, 0x22, 0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01,
    0x01, 0x05, 0x00, 0x03, 0x82, 0x01, 0x0f, 0x00,
];

/// Who must have signed a CDM's metadata, and for which item.
#[derive(Clone, Copy)]
pub struct Anchors<'a> {
    /// The publisher's RSAPublicKey (DER) and its algorithm.
    pub publisher: &'a [u8],
    pub publisher_algorithm: &'static dyn VerificationAlgorithm,
    /// The store's RSAPublicKey (DER) and its algorithm.
    pub webstore: &'a [u8],
    pub webstore_algorithm: &'static dyn VerificationAlgorithm,
    /// The `item_id` the payload must name.
    pub item_id: &'a str,
}

/// Google's anchors for the Widevine CDM. The publisher key is 1024-bit RSA, which is
/// why the store's 2048-bit signature is required as well.
pub const GOOGLE: Anchors<'static> = Anchors {
    publisher: WIDEVINE_PUBLISHER_SPKI.split_at(SPKI_1024_HEADER.len()).1,
    publisher_algorithm: &RSA_PKCS1_1024_8192_SHA256_FOR_LEGACY_USE_ONLY,
    webstore: WEBSTORE_SPKI.split_at(SPKI_2048_HEADER.len()).1,
    webstore_algorithm: &RSA_PKCS1_2048_8192_SHA256,
    item_id: WIDEVINE_ID,
};

/// What became of the Widevine CDM at start. The numbers are those
/// `cef_widevine_cdm_verdict` of the patched libcef returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Widevine is off: the hint and every CDM directory are ignored.
    Off,
    /// A CDM Google signed is loaded.
    Loaded,
    /// Widevine is on but no CDM is installed yet (no hint).
    Missing,
    /// Refused: the hint names a directory outside `<profile>/WidevineCdm`, or is not
    /// a hint.
    Outside,
    /// Refused: the signed metadata is missing, malformed, signed by another key or for
    /// another item, or does not list the library.
    Unsigned,
    /// Refused: the library differs from the one Google signed.
    Mismatch,
    /// Refused: the library could not be read, or is too large.
    Unreadable,
}

impl Verdict {
    /// The verdict of the patched libcef's `cef_widevine_cdm_verdict`.
    pub fn from_code(code: i32) -> Option<Verdict> {
        Some(match code {
            0 => Verdict::Off,
            1 => Verdict::Loaded,
            2 => Verdict::Missing,
            3 => Verdict::Outside,
            4 => Verdict::Unsigned,
            5 => Verdict::Mismatch,
            6 => Verdict::Unreadable,
            _ => return None,
        })
    }

    /// Whether a CDM was refused.
    pub fn refused(self) -> bool {
        matches!(
            self,
            Verdict::Outside | Verdict::Unsigned | Verdict::Mismatch | Verdict::Unreadable
        )
    }

    /// Why a CDM was refused, as a sentence's end ("... because {reason}").
    pub fn reason(self) -> &'static str {
        match self {
            Verdict::Off => "Widevine is off",
            Verdict::Loaded => "Google signed it",
            Verdict::Missing => "none is installed yet",
            Verdict::Outside => "its hint names a directory outside the profile's WidevineCdm",
            Verdict::Unsigned => "Google's signature over it is missing or does not hold",
            Verdict::Mismatch => "the library differs from the one Google signed",
            Verdict::Unreadable => "its library could not be read",
        }
    }
}

/// The directory a hint file names: its `Path`, which must be an absolute path.
pub fn parse_hint(text: &str) -> Option<PathBuf> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let path = PathBuf::from(value.get("Path")?.as_str()?);
    path.is_absolute().then_some(path)
}

/// Whether `dir`, a hint's directory, is a version directory directly inside `cdm_root`
/// (`<profile>/WidevineCdm`), compared without the file system: no `.` or `..`, and a
/// last component of digits and dots, as the component updater names versions.
pub fn inside(dir: &Path, cdm_root: &Path) -> bool {
    let Some(name) = dir.file_name() else {
        return false;
    };
    let version = name.to_str().is_some_and(|n| {
        !n.is_empty()
            && n.bytes().all(|b| b.is_ascii_digit() || b == b'.')
            && n.bytes().any(|b| b.is_ascii_digit())
    });
    // Compared as written, byte for byte: `Path` comparisons skip `.` components and
    // repeated separators, which would let a hint spell the directory another way.
    let plain = !dir
        .components()
        .any(|c| matches!(c, PathPart::ParentDir | PathPart::CurDir));
    version && plain && dir.as_os_str() == cdm_root.join(name).as_os_str()
}

fn sha256(data: &[u8]) -> [u8; 32] {
    let digest = ring::digest::digest(&ring::digest::SHA256, data);
    let mut out = [0u8; 32];
    out.copy_from_slice(digest.as_ref());
    out
}

/// The root of `data`'s SHA-256 tree hash as Chromium computes it for extension and
/// component contents (`extensions::ComputeTreeHashRoot`): one hash per 4096-byte block
/// (one hash of nothing for empty data), then each level hashes up to 128 digests of the
/// level below, until one is left.
pub fn tree_hash_root(data: &[u8]) -> [u8; 32] {
    let mut level: Vec<[u8; 32]> = if data.is_empty() {
        vec![sha256(&[])]
    } else {
        data.chunks(BLOCK).map(sha256).collect()
    };
    while level.len() > 1 {
        level = level.chunks(BRANCH).map(|c| sha256(&c.concat())).collect();
    }
    level[0]
}

fn decode(text: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD_INDIFFERENT
        .decode(text)
        .ok()
}

/// Checks that `library`, the file at `relative` (`LIBRARY`) inside a CDM directory, is
/// one `anchors` signed in `metadata` (the directory's `METADATA`). Returns the version
/// the metadata names, or [`Verdict::Unsigned`] or [`Verdict::Mismatch`].
pub fn verify(
    anchors: &Anchors<'_>,
    metadata: &[u8],
    relative: &str,
    library: &[u8],
) -> Result<String, Verdict> {
    let unsigned = Verdict::Unsigned;
    let top: serde_json::Value = serde_json::from_slice(metadata).map_err(|_| unsigned)?;
    let signed = top
        .as_array()
        .ok_or(unsigned)?
        .iter()
        .find(|e| e.get("description").and_then(|d| d.as_str()) == Some("treehash per file"))
        .and_then(|e| e.get("signed_content"))
        .ok_or(unsigned)?;
    let payload = signed
        .get("payload")
        .and_then(|p| p.as_str())
        .ok_or(unsigned)?;
    let signatures = signed
        .get("signatures")
        .and_then(|s| s.as_array())
        .ok_or(unsigned)?;
    for (kid, key, algorithm) in [
        ("publisher", anchors.publisher, anchors.publisher_algorithm),
        ("webstore", anchors.webstore, anchors.webstore_algorithm),
    ] {
        let entry = signatures
            .iter()
            .find(|s| s.pointer("/header/kid").and_then(|k| k.as_str()) == Some(kid))
            .ok_or(unsigned)?;
        let protected = entry
            .get("protected")
            .and_then(|p| p.as_str())
            .ok_or(unsigned)?;
        let signature = entry
            .get("signature")
            .and_then(|s| s.as_str())
            .and_then(decode)
            .ok_or(unsigned)?;
        // The JWS signing input: the encoded header and payload as they are written.
        let input = format!("{protected}.{payload}");
        UnparsedPublicKey::new(algorithm, key)
            .verify(input.as_bytes(), &signature)
            .map_err(|_| unsigned)?;
    }
    let payload: serde_json::Value =
        serde_json::from_slice(&decode(payload).ok_or(unsigned)?).map_err(|_| unsigned)?;
    if payload.get("item_id").and_then(|i| i.as_str()) != Some(anchors.item_id) {
        return Err(unsigned);
    }
    let version = payload
        .get("item_version")
        .and_then(|v| v.as_str())
        .ok_or(unsigned)?
        .to_string();
    let expected: Vec<Vec<u8>> = payload
        .get("content_hashes")
        .and_then(|h| h.as_array())
        .ok_or(unsigned)?
        .iter()
        .filter(|h| {
            h.get("format").and_then(|f| f.as_str()) == Some("treehash")
                && h.get("block_size").and_then(|b| b.as_u64()) == Some(BLOCK as u64)
                && h.get("hash_block_size").and_then(|b| b.as_u64()) == Some(BLOCK as u64)
                && h.get("digest").and_then(|d| d.as_str()).unwrap_or("sha256") == "sha256"
        })
        .filter_map(|h| h.get("files").and_then(|f| f.as_array()))
        .flatten()
        .filter(|f| f.get("path").and_then(|p| p.as_str()) == Some(relative))
        .filter_map(|f| f.get("root_hash").and_then(|r| r.as_str()).and_then(decode))
        .collect();
    if expected.is_empty() {
        return Err(unsigned);
    }
    let root = tree_hash_root(library);
    if expected.iter().any(|e| e.as_slice() == root) {
        Ok(version)
    } else {
        Err(Verdict::Mismatch)
    }
}

/// What [`check_profile`] found: a warning for standard error, and the text of a notice
/// for the window when the finding means that something tampered with the profile or
/// that protected video will not play.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub warning: String,
    pub notice: Option<String>,
}

/// Reads at most `max` bytes of `path`; `None` when it cannot be read or is larger.
fn read_limited(path: &Path, max: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let mut data = Vec::new();
    file.take(max + 1).read_to_end(&mut data).ok()?;
    (data.len() as u64 <= max).then_some(data)
}

/// The verdict on the CDM directory `dir` a hint named, under `cdm_root`.
fn judge(anchors: &Anchors<'_>, dir: Option<&Path>, cdm_root: &Path) -> Verdict {
    let Some(dir) = dir.filter(|d| inside(d, cdm_root)) else {
        return Verdict::Outside;
    };
    // Without readable metadata there is no signature to check.
    let Some(metadata) = read_limited(&dir.join(METADATA), MAX_METADATA) else {
        return Verdict::Unsigned;
    };
    let Some(library) = read_limited(&dir.join(LIBRARY), MAX_LIBRARY) else {
        return Verdict::Unreadable;
    };
    match verify(anchors, &metadata, LIBRARY, &library) {
        Ok(_) => Verdict::Loaded,
        Err(verdict) => verdict,
    }
}

/// Renames the hint to [`SET_ASIDE`], or removes it when that fails.
fn set_aside(hint: &Path, cdm_root: &Path) -> Result<(), String> {
    match std::fs::rename(hint, cdm_root.join(SET_ASIDE)) {
        Ok(()) => Ok(()),
        Err(rename) => std::fs::remove_file(hint).map_err(|remove| format!("{rename}; {remove}")),
    }
}

/// The tripwire, run before CEF starts on profile `root`. `widevine` is the user's
/// choice; `patched` whether the libcef has the patch that enforces it.
///
/// - With the patch, a hint while Widevine is on is left to the libcef, which reports
///   its verdict after start; while Widevine is off the libcef ignores a hint, and only
///   one naming a directory outside the profile is set aside and reported, since only
///   a program other than the browser writes such a hint.
/// - Without it, a hint is set aside when Widevine is off, or when it names a library
///   Google did not sign; a notice follows whenever the library was not Google's.
///
/// Setting aside renames the hint to [`SET_ASIDE`]. `None` when there is nothing to say.
pub fn check_profile(root: &Path, widevine: bool, patched: bool) -> Option<Finding> {
    check_profile_with(&GOOGLE, root, widevine, patched)
}

/// [`check_profile`] with the signers `anchors`.
fn check_profile_with(
    anchors: &Anchors<'_>,
    root: &Path,
    widevine: bool,
    patched: bool,
) -> Option<Finding> {
    let cdm_root = root.join(CDM_DIR);
    let hint = cdm_root.join(HINT_FILE);
    if let Err(e) = std::fs::symlink_metadata(&hint)
        && e.kind() == std::io::ErrorKind::NotFound
    {
        return None;
    }
    let dir = read_limited(&hint, MAX_METADATA)
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .and_then(|text| parse_hint(&text));
    let named = dir.as_deref().map_or_else(
        || "nothing readable".to_string(),
        |d| d.display().to_string(),
    );
    let verdict = if patched {
        if widevine || dir.as_deref().is_some_and(|d| inside(d, &cdm_root)) {
            return None;
        }
        Verdict::Outside
    } else {
        let verdict = judge(anchors, dir.as_deref(), &cdm_root);
        if widevine && verdict == Verdict::Loaded {
            return None;
        }
        verdict
    };
    let why = if widevine {
        verdict.reason()
    } else {
        Verdict::Off.reason()
    };
    let engine = if patched {
        "This build's engine (libcef) would have ignored it."
    } else {
        "This build's engine (libcef) lacks the patch that checks CDMs, so the check runs once, before the engine starts."
    };
    Some(match set_aside(&hint, &cdm_root) {
        Ok(()) => Finding {
            warning: format!(
                "set aside the Widevine hint {} (it names {named}) as {SET_ASIDE}, because {why}{}",
                hint.display(),
                if verdict.refused() && !widevine {
                    format!(" and {}", verdict.reason())
                } else {
                    String::new()
                }
            ),
            notice: verdict.refused().then(|| {
                format!(
                    "A Widevine CDM was kept out of the browser's processes because {}. A program you did not choose may have put it in the profile. {engine}",
                    verdict.reason()
                )
            }),
        },
        Err(e) => Finding {
            warning: format!(
                "the Widevine hint {} (it names {named}) could not be set aside: {e}{}",
                hint.display(),
                if patched {
                    ""
                } else {
                    "; Chromium will load the library it names"
                }
            ),
            notice: (!patched).then(|| {
                format!(
                    "A Widevine CDM that may not be Google's could not be kept out of the browser's processes: {} could not be moved. {engine}",
                    hint.display()
                )
            }),
        },
    })
}

#[cfg(test)]
mod tests;
