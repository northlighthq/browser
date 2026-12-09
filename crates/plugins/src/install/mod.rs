//! Installed plugins (`docs/plugins/packages.md`, sections 3, 6, 7 and 9): the install
//! records, the checks a package passes to be installed, updated, rolled back or
//! loaded, and what is sealed under a vault keyring about them.
//!
//! Pure: the browser reads and writes the files and hands the bytes in. A package is
//! checked from its bytes every time, in the same order: the container's layout, the
//! signature, every file's digest, the manifest, the files the manifest names, and the
//! pinned key. Nothing a package or the records claim is taken without those checks.

pub mod marketplaces;
pub mod records;
pub mod seal;
pub mod start;
pub mod update;

use package::container::{self, Package};
use package::manifest::{self, Manifest, Vocabulary};
use records::Installed;
use seal::sha256;

/// A package that passed every check of its own, with its parsed manifest.
#[derive(Debug)]
pub struct Checked<'a> {
    pub package: Package<'a>,
    pub manifest: Manifest,
    /// SHA-256 of the package file, hex.
    pub sha256: String,
}

/// Checks a package's bytes on their own: layout, signature, digests, manifest and the
/// files it names. Unsigned packages (written by `devkit pack` before `devkit sign`) are
/// refused.
pub fn check<'a>(bytes: &'a [u8], vocabulary: &dyn Vocabulary) -> Result<Checked<'a>, String> {
    let read = container::read(bytes).map_err(|e| e.to_string())?;
    if read.is_unsigned() {
        return Err("the package is not signed; sign it with devkit sign".to_string());
    }
    let package = read.verify().map_err(|e| e.to_string())?;
    let manifest = manifest::parse(package.manifest(), vocabulary)
        .map_err(|e| format!("its manifest is invalid: {e}"))?;
    package
        .check_manifest(&manifest)
        .map_err(|e| e.to_string())?;
    Ok(Checked {
        package,
        manifest,
        sha256: records::hex(&sha256(bytes)),
    })
}

/// Checks the package kept for an installed plugin when it is loaded: the bytes are the
/// ones recorded at install (digest), every check of [`check`] passes, it is signed by
/// the pinned key, and it is the recorded plugin and version. Any failure means the
/// package changed outside the browser.
pub fn verify_installed<'a>(
    bytes: &'a [u8],
    installed: &Installed,
    vocabulary: &dyn Vocabulary,
) -> Result<Checked<'a>, String> {
    if sha256(bytes) != installed.package_sha256 {
        return Err("its package is not the one installed".to_string());
    }
    let checked = check(bytes, vocabulary)?;
    if *checked.package.key() != installed.key {
        return Err("its package is not signed by the pinned publisher key".to_string());
    }
    if checked.manifest.id != installed.record.id || checked.manifest.version != installed.version {
        return Err(format!(
            "its package is {} {}, not the recorded {} {}",
            checked.manifest.id,
            checked.manifest.version,
            installed.record.id,
            installed.record.version
        ));
    }
    Ok(checked)
}

/// What the plugin hosts need to run the logic of a checked package; `None` for a
/// package without logic (themes, declarative widgets).
pub fn spec(
    checked: &Checked<'_>,
    settings: Option<&crate::settings::Schema>,
    widgets: &[crate::widgets::WidgetFile],
) -> Result<Option<crate::supervisor::PluginSpec>, String> {
    let Some(logic) = &checked.manifest.logic else {
        return Ok(None);
    };
    // `check_manifest` made sure every file the manifest names is in the package.
    let module = checked
        .package
        .file(logic.module.as_str())
        .ok_or_else(|| format!("its module {} is missing", logic.module.as_str()))?;
    crate::unpacked::spec_of(&checked.manifest, module.to_vec(), settings, widgets).map(Some)
}

/// The settings schema a checked package declares, checked as for a plugin directory
/// (`unpacked::settings_of`).
pub fn settings(checked: &Checked<'_>) -> Result<Option<crate::settings::Schema>, String> {
    crate::unpacked::settings_of(&checked.manifest, |path, limit| {
        package_file(checked, path, limit)
    })
    .map_err(|(path, e)| format!("its settings schema {path}: {e}"))
}

/// The widget files a checked package declares, checked as for a plugin directory
/// (`unpacked::widgets_of`).
pub fn widgets(checked: &Checked<'_>) -> Result<Vec<crate::widgets::WidgetFile>, String> {
    crate::unpacked::widgets_of(&checked.manifest, |path, limit| {
        package_file(checked, path, limit)
    })
    .map_err(|(path, e)| format!("its widget file {path}: {e}"))
}

/// The filter lists and request rule files a checked package declares, checked as for
/// a plugin directory (`blocking::blocking_of`).
pub fn blocking(checked: &Checked<'_>) -> Result<crate::blocking::Blocking, String> {
    crate::blocking::blocking_of(&checked.manifest, |path, limit| {
        package_file(checked, path, limit)
    })
    .map_err(|(path, e)| format!("its list or rule file {path}: {e}"))
}

/// The PNG files of a checked package its address-bar rows may name as icons, its
/// manifest's icon among them (`row_icons::select`), as `(path, bytes)`, and why others
/// were left out; nothing for a plugin that does not contribute to the address bar.
pub fn row_icons(checked: &Checked<'_>) -> (Vec<(String, Vec<u8>)>, Vec<String>) {
    if !crate::row_icons::wanted(&checked.manifest) {
        return (Vec::new(), Vec::new());
    }
    let entries = checked.package.entries();
    let (taken, left) = crate::row_icons::select(
        entries.iter().map(|e| (e.path(), e.contents().len())),
        checked.manifest.icon.as_str(),
    );
    let files = taken
        .into_iter()
        .filter_map(|path| {
            let entry = entries.iter().find(|e| e.path() == path)?;
            Some((path.to_string(), entry.contents().to_vec()))
        })
        .collect();
    (files, left)
}

/// The bytes of the package's file at `path`, refused over `limit` bytes.
fn package_file(checked: &Checked<'_>, path: &str, limit: usize) -> Result<Vec<u8>, String> {
    let bytes = checked
        .package
        .file(path)
        .ok_or_else(|| "is missing from the package".to_string())?;
    if bytes.len() > limit {
        return Err(format!("is larger than {limit} bytes"));
    }
    Ok(bytes.to_vec())
}

#[cfg(test)]
mod tests;
