//! Plugins loaded from a directory instead of a package (`--load-plugin=<dir>`), for
//! developing a plugin on a throwaway profile.
//!
//! An unpacked plugin is not signed and not installed: nothing about it is stored, it
//! is granted nothing when it loads, and it lasts as long as the browser runs. Its
//! files are read with the package's rules all the same: the manifest is checked like a
//! package's, every file it names must be a regular file inside the directory, reached
//! without following a symbolic link (a link could make the browser read any file the
//! user can), and within the sizes a package allows.

use crate::blocking::{Blocking, blocking_of};
use crate::capabilities::{Capability, Grade};
use crate::placement::host_for;
use crate::settings::{MAX_SCHEMA_BYTES, Schema};
use crate::supervisor::{PluginSpec, Program};
use crate::widgets::{self, Declared, WidgetFile};
use ipc::events::EventKind;
use ipc::json::Json;
use package::container::{MAX_FILE, MAX_ICON};
use package::manifest::{MAX_MANIFEST, Manifest, Vocabulary, parse};
use std::collections::BTreeSet;
#[cfg(target_os = "linux")]
use std::fs::File;
#[cfg(target_os = "linux")]
use std::io::Read;
#[cfg(target_os = "linux")]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The manifest's file name in a plugin directory, as in a package.
pub const MANIFEST: &str = "plugin.json";

/// An unpacked plugin, read and checked.
#[derive(Debug, Clone)]
pub struct Unpacked {
    /// The directory, as given.
    pub directory: PathBuf,
    pub manifest: Manifest,
    /// What the plugin hosts need to run its logic; `None` for a declarative plugin.
    /// Its configuration is the settings' defaults; the caller replaces it with the
    /// values kept for the plugin.
    pub spec: Option<PluginSpec>,
    /// Its widget files, read and checked, in the manifest's order.
    pub widgets: Vec<WidgetFile>,
    /// The settings schema, when the manifest declares one.
    pub settings: Option<Schema>,
    /// Its filter lists and request rule files, checked.
    pub blocking: Blocking,
    /// The theme files it contributes as `(path, bytes)`, in the manifest's order,
    /// unparsed: themes follow the browser's theme rules, which this crate does not
    /// know.
    pub theme_files: Vec<(String, Vec<u8>)>,
    /// The PNG files its address-bar rows may name as icons, as `(path, bytes)`, not
    /// decoded (`row_icons`), and why others were left out.
    pub row_icons: (Vec<(String, Vec<u8>)>, Vec<String>),
}

/// Reads the plugin in `directory`. Fails with a message naming the directory or the
/// file and what is wrong with it.
pub fn read(directory: &Path, vocabulary: &dyn Vocabulary) -> Result<Unpacked, String> {
    let at = |what: &str, e: String| format!("{}: {what}: {e}", directory.display());
    let bytes = read_inside(directory, MANIFEST, MAX_MANIFEST).map_err(|e| at(MANIFEST, e))?;
    let manifest = parse(&bytes, vocabulary).map_err(|e| at(MANIFEST, e.to_string()))?;
    for file in manifest.files() {
        let limit = if file == &manifest.icon {
            MAX_ICON
        } else {
            MAX_FILE
        };
        // Read once to check it is there and within its size; the module is kept.
        read_inside(directory, file.as_str(), limit).map_err(|e| at(file.as_str(), e))?;
    }
    let widget_files = widgets_of(&manifest, |path, limit| read_inside(directory, path, limit))
        .map_err(|(path, e)| at(&path, e))?;
    let settings = settings_of(&manifest, |path, limit| read_inside(directory, path, limit))
        .map_err(|(path, e)| at(&path, e))?;
    let blocking = blocking_of(&manifest, |path, limit| read_inside(directory, path, limit))
        .map_err(|(path, e)| at(&path, e))?;
    let mut theme_files = Vec::new();
    for theme in &manifest.contributes.themes {
        let path = theme.file.as_str();
        let bytes = read_inside(directory, path, MAX_FILE).map_err(|e| at(path, e))?;
        theme_files.push((path.to_string(), bytes));
    }
    let spec = match &manifest.logic {
        None => None,
        Some(logic) => {
            let module = read_inside(directory, logic.module.as_str(), MAX_FILE)
                .map_err(|e| at(logic.module.as_str(), e))?;
            Some(
                spec_of(&manifest, module, settings.as_ref(), &widget_files)
                    .map_err(|e| at(MANIFEST, e))?,
            )
        }
    };
    let row_icons = if crate::row_icons::wanted(&manifest) {
        row_icons_of(directory, manifest.icon.as_str())
    } else {
        (Vec::new(), Vec::new())
    };
    Ok(Unpacked {
        directory: directory.to_path_buf(),
        manifest,
        spec,
        widgets: widget_files,
        settings,
        blocking,
        theme_files,
        row_icons,
    })
}

/// The row icon candidates of the plugin `directory`, `mark` (its manifest's icon)
/// among them (`row_icons::select`), read as package files are (no links followed),
/// and why others were left out. Directories and files that cannot be listed or read
/// are left out with the reason.
fn row_icons_of(directory: &Path, mark: &str) -> (Vec<(String, Vec<u8>)>, Vec<String>) {
    let mut found: Vec<(String, usize)> = Vec::new();
    let mut left = Vec::new();
    // Row icon paths have at most four segments (`ipc::names::RowIcon`).
    let mut pending: Vec<(PathBuf, String, usize)> =
        vec![(directory.to_path_buf(), String::new(), 1)];
    while let Some((dir, prefix, depth)) = pending.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) => {
                left.push(format!("cannot list {}: {e}", dir.display()));
                continue;
            }
        };
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let path = format!("{prefix}{name}");
            // `file_type` does not follow links: a link is neither a file nor a directory.
            match entry.file_type() {
                Ok(kind) if kind.is_dir() && depth < 4 => {
                    pending.push((entry.path(), format!("{path}/"), depth + 1));
                }
                Ok(kind) if kind.is_file() && path.ends_with(".png") => {
                    let size = entry.metadata().map_or(usize::MAX, |m| {
                        usize::try_from(m.len()).unwrap_or(usize::MAX)
                    });
                    found.push((path, size));
                }
                _ => {}
            }
        }
    }
    let (taken, mut refused) =
        crate::row_icons::select(found.iter().map(|(p, n)| (p.as_str(), *n)), mark);
    left.append(&mut refused);
    let mut files = Vec::new();
    for path in taken {
        let limit = if path == mark {
            MAX_ICON
        } else {
            crate::row_icons::MAX_BYTES
        };
        match read_inside(directory, path, limit) {
            Ok(bytes) => files.push((path.to_string(), bytes)),
            Err(e) => left.push(e),
        }
    }
    (files, left)
}

/// The settings schema `manifest` declares, read with `read_file(path, limit)` from a
/// plugin directory or a package, parsed and checked against the manifest (settings
/// that grant hosts need `net:user`). Fails with the file's path and what is wrong.
pub fn settings_of(
    manifest: &Manifest,
    read_file: impl FnOnce(&str, usize) -> Result<Vec<u8>, String>,
) -> Result<Option<Schema>, (String, String)> {
    let Some(declared) = &manifest.contributes.settings else {
        return Ok(None);
    };
    let path = declared.schema.as_str();
    let fail = |e: String| (path.to_string(), e);
    let bytes = read_file(path, MAX_SCHEMA_BYTES).map_err(fail)?;
    let schema = Schema::parse(&bytes, declared.version).map_err(|e| fail(e.to_string()))?;
    let lists_net_user = manifest
        .required
        .iter()
        .chain(&manifest.optional)
        .any(|c| matches!(c, package::manifest::Capability::Named(name) if name == "net:user"));
    if schema.grants_hosts() && !lists_net_user {
        return Err(fail(
            "has settings that grant hosts, but the manifest does not list net:user".to_string(),
        ));
    }
    Ok(Some(schema))
}

/// The widget files `manifest` declares, read with `read_file(path, limit)` from a
/// plugin directory or a package and checked against the manifest, in the manifest's
/// order. Fails with the file's path and what is wrong with it.
pub fn widgets_of(
    manifest: &Manifest,
    mut read_file: impl FnMut(&str, usize) -> Result<Vec<u8>, String>,
) -> Result<Vec<WidgetFile>, (String, String)> {
    let data_sources: Vec<String> = manifest
        .contributes
        .data_sources
        .iter()
        .map(|s| s.id.clone())
        .collect();
    let mut files = Vec::new();
    for widget in &manifest.contributes.widgets {
        let path = widget.file.as_str();
        let fail = |e: String| (path.to_string(), e);
        let bytes = read_file(path, MAX_FILE).map_err(fail)?;
        let declared = Declared {
            id: &widget.id,
            has_logic: manifest.logic.is_some(),
            data_sources: &data_sources,
        };
        files.push(widgets::parse(&bytes, &declared).map_err(fail)?);
    }
    Ok(files)
}

/// What the plugin hosts need to run the logic of `manifest`, whose module's bytes are
/// `module` (read from a package or a plugin directory and checked by the caller),
/// whose settings are `settings` (their defaults are its first configuration) and
/// whose widget files are `widgets`. Fails when the manifest has no logic or its module
/// or events are not ones the hosts know.
pub fn spec_of(
    manifest: &Manifest,
    module: Vec<u8>,
    settings: Option<&Schema>,
    widgets: &[WidgetFile],
) -> Result<PluginSpec, String> {
    let logic = manifest
        .logic
        .as_ref()
        .ok_or_else(|| format!("plugin {} has no logic", manifest.id))?;
    let program = Program::for_module(logic.module.as_str()).ok_or_else(|| {
        format!(
            "{} is neither a .wasm nor a .js module",
            logic.module.as_str()
        )
    })?;
    let mut wake = BTreeSet::new();
    for event in manifest.events.iter().filter(|e| e.wake) {
        let kind = EventKind::ALL
            .iter()
            .find(|k| k.name() == event.kind)
            .ok_or_else(|| format!("{} is not an event kind of the bus", event.kind))?;
        wake.insert(*kind);
    }
    let defaults = settings.map(Schema::defaults).unwrap_or_default();
    let config = Json::new(serde_json::Value::Object(defaults))
        .map_err(|e| format!("cannot build its configuration: {e}"))?;
    Ok(PluginSpec {
        id: manifest.id.clone(),
        kind: host_for(manifest),
        program,
        module: Arc::from(module),
        memory_mib: logic.memory_mib,
        api: manifest.api,
        wake,
        config,
        logic_widgets: widgets
            .iter()
            .filter(|w| w.logic)
            .map(|w| w.id.clone())
            .collect(),
        storage: manifest.storage,
        commands: manifest
            .contributes
            .commands
            .iter()
            .map(|c| c.id.clone())
            .collect(),
    })
}

/// The bytes of the file at package path `path` inside `directory`, refusing a symbolic
/// link at any step below `directory`, anything but a regular file, and a file over
/// `limit` bytes.
#[cfg(target_os = "linux")]
fn read_inside(directory: &Path, path: &str, limit: usize) -> Result<Vec<u8>, String> {
    let mut current = directory.to_path_buf();
    let segments: Vec<&str> = path.split('/').collect();
    for (i, segment) in segments.iter().enumerate() {
        // Package paths have no empty, `.` or `..` segments; a manifest's paths were
        // checked by the parser, and `MANIFEST` is a constant.
        if segment.is_empty() || *segment == "." || *segment == ".." {
            return Err(format!("{path} is not a package path"));
        }
        current.push(segment);
        let meta = std::fs::symlink_metadata(&current)
            .map_err(|e| format!("cannot read {}: {e}", current.display()))?;
        if meta.file_type().is_symlink() {
            return Err(format!(
                "{} is a symbolic link, which a plugin directory may not hold",
                current.display()
            ));
        }
        let last = i + 1 == segments.len();
        if !last && !meta.is_dir() {
            return Err(format!("{} is not a directory", current.display()));
        }
    }
    // O_NOFOLLOW: a link put in place after the check above is refused, not followed.
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&current)
        .map_err(|e| format!("cannot open {}: {e}", current.display()))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("cannot read {}: {e}", current.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a regular file", current.display()));
    }
    let mut bytes = Vec::new();
    // One byte more than allowed, to tell a file at the limit from a larger one.
    File::take(file, limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read {}: {e}", current.display()))?;
    if bytes.len() > limit {
        return Err(format!(
            "{} is larger than {limit} bytes",
            current.display()
        ));
    }
    Ok(bytes)
}

/// Plugin directories are read only on Linux: the read above relies on `O_NOFOLLOW` to
/// refuse a link put in place after its check. Packages, which are read from memory,
/// work everywhere.
#[cfg(not(target_os = "linux"))]
fn read_inside(_directory: &Path, _path: &str, _limit: usize) -> Result<Vec<u8>, String> {
    Err(format!(
        "plugin directories are not supported on {}",
        std::env::consts::OS
    ))
}

/// Whether a developer may grant `capability` to plugin `plugin` with `plugin_grant`:
/// only to an unpacked plugin (`installed` false; installed plugins get grants only
/// through the consent of their install card and settings), never a sensitive
/// capability, and only one its manifest lists (`listed`).
pub fn check_dev_grant(
    plugin: &str,
    installed: bool,
    listed: &BTreeSet<Capability>,
    capability: Capability,
) -> Result<(), String> {
    if installed {
        return Err(format!(
            "plugin {plugin} is installed; its grants change only in its settings, with the user's consent"
        ));
    }
    if capability.grade() == Grade::Sensitive {
        return Err(format!(
            "{} is sensitive and needs the consent of an installation; unpacked plugins cannot have it",
            capability.name()
        ));
    }
    if !listed.contains(&capability) {
        return Err(format!(
            "plugin {plugin} does not list {} in its manifest",
            capability.name()
        ));
    }
    Ok(())
}

#[cfg(test)]
#[cfg(target_os = "linux")]
mod tests {
    use super::*;
    use crate::placement::HostKind;
    use std::os::unix::fs::symlink;

    #[test]
    fn development_grants_go_only_to_unpacked_plugins_for_listed_non_sensitive_capabilities() {
        let listed: BTreeSet<Capability> = Capability::ALL.into_iter().collect();
        for capability in Capability::ALL {
            let unpacked = check_dev_grant("org.example.a", false, &listed, capability);
            assert_eq!(
                unpacked.is_ok(),
                capability.grade() != Grade::Sensitive,
                "{}",
                capability.name()
            );
            assert!(check_dev_grant("org.example.a", true, &listed, capability).is_err());
            assert!(check_dev_grant("org.example.a", false, &BTreeSet::new(), capability).is_err());
        }
    }

    /// The browser's catalogs as far as these tests need them.
    struct Catalog;

    impl Vocabulary for Catalog {
        fn is_capability(&self, name: &str) -> bool {
            Capability::from_name(name).is_some()
        }
        fn reveals_browsing_data(&self, _: &str) -> bool {
            false
        }
        fn is_event_kind(&self, kind: &str) -> bool {
            EventKind::ALL.iter().any(|k| k.name() == kind)
        }
        fn is_menu_context(&self, _: &str) -> bool {
            false
        }
        fn check_when(&self, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn check_hotkey(&self, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn is_piece(&self, _: &str) -> bool {
            false
        }
    }

    /// A fresh directory under the system's temporary directory, removed on drop.
    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Dir {
            let path = std::env::temp_dir()
                .join(format!("plugins-unpacked-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Dir(path)
        }
        fn write(&self, path: &str, bytes: &[u8]) {
            let path = self.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn manifest(capabilities: &str) -> String {
        format!(
            r#"{{"manifest_version": 1, "id": "org.example.dev", "name": "Dev",
                "version": "0.1.0", "api": 1, "description": "Under development.",
                "publisher": {{"name": "Me"}}, "icon": "img/icon.png",
                "logic": {{"module": "logic.wasm", "memory_mib": 8}},
                "capabilities": {{"optional": [{capabilities}]}},
                "events": [{{"kind": "tab.created", "wake": true}},
                           {{"kind": "tab.closed", "wake": false}}]}}"#
        )
    }

    fn plugin(name: &str, capabilities: &str) -> Dir {
        let dir = Dir::new(name);
        dir.write(MANIFEST, manifest(capabilities).as_bytes());
        dir.write("img/icon.png", b"\x89PNG");
        dir.write("logic.wasm", b"\0asm\x01\0\0\0");
        dir
    }

    #[test]
    fn a_plugin_directory_becomes_a_spec_with_its_wake_kinds_and_placement() {
        let dir = plugin("spec", r#""tabs.read""#);
        let unpacked = read(&dir.0, &Catalog).unwrap();
        let spec = unpacked.spec.unwrap();
        assert_eq!(spec.id, "org.example.dev");
        assert_eq!(spec.kind, HostKind::Shared);
        assert_eq!(&spec.module[..], b"\0asm\x01\0\0\0");
        assert_eq!(spec.memory_mib, 8);
        assert_eq!(spec.wake, [EventKind::TabCreated].into());
    }

    #[test]
    fn a_js_module_runs_in_the_javascript_host() {
        let dir = Dir::new("js");
        let source = manifest("").replace("logic.wasm", "logic.js");
        dir.write(MANIFEST, source.as_bytes());
        dir.write("img/icon.png", b"\x89PNG");
        dir.write("logic.js", b"export function start() {}");
        let spec = read(&dir.0, &Catalog).unwrap().spec.unwrap();
        assert_eq!(spec.program, Program::Js);
        assert_eq!(&spec.module[..], b"export function start() {}");
        assert_eq!(spec.program.executable(), "plugin-host-js");
    }

    #[test]
    fn theme_files_come_in_the_manifests_order_and_a_link_is_refused() {
        let dir = Dir::new("themes");
        let source = manifest("").replace(
            r#""events":"#,
            r#""contributes": {"themes": [{"id": "night", "file": "themes/night.json"},
                                          {"id": "day", "file": "themes/day.json"}]},
               "events":"#,
        );
        dir.write(MANIFEST, source.as_bytes());
        dir.write("img/icon.png", b"\x89PNG");
        dir.write("logic.wasm", b"\0asm\x01\0\0\0");
        dir.write("themes/night.json", b"night");
        dir.write("themes/day.json", b"day");
        let unpacked = read(&dir.0, &Catalog).unwrap();
        assert_eq!(
            unpacked.theme_files,
            [
                ("themes/night.json".to_string(), b"night".to_vec()),
                ("themes/day.json".to_string(), b"day".to_vec()),
            ]
        );
        std::fs::remove_file(dir.0.join("themes/day.json")).unwrap();
        std::os::unix::fs::symlink(
            dir.0.join("themes/night.json"),
            dir.0.join("themes/day.json"),
        )
        .unwrap();
        let error = read(&dir.0, &Catalog).unwrap_err();
        assert!(error.contains("symbolic link"), "{error}");
    }

    #[test]
    fn an_address_bar_plugin_takes_its_small_pngs_and_its_icon_as_row_icons_and_no_link() {
        let dir = Dir::new("row-icons");
        let source = manifest(r#""omnibox.keyword""#).replace(
            r#""events":"#,
            r#""contributes": {"omnibox": {"keyword": "dv"}}, "events":"#,
        );
        dir.write(MANIFEST, source.as_bytes());
        // The manifest's icon, the rows' mark: taken although larger than a row icon.
        let mark = vec![7; crate::row_icons::MAX_BYTES + 1];
        dir.write("img/icon.png", &mark);
        dir.write("logic.wasm", b"\0asm\x01\0\0\0");
        dir.write("icons/row.png", b"row");
        dir.write("icons/big.png", &vec![0; crate::row_icons::MAX_BYTES + 1]);
        dir.write("a/b/c/d/deep.png", b"deep");
        dir.write("notes.txt", b"text");
        std::os::unix::fs::symlink(dir.0.join("icons/row.png"), dir.0.join("icons/link.png"))
            .unwrap();
        let (icons, left) = read(&dir.0, &Catalog).unwrap().row_icons;
        assert_eq!(
            icons,
            [
                ("icons/row.png".to_string(), b"row".to_vec()),
                ("img/icon.png".to_string(), mark),
            ]
        );
        assert_eq!(left.len(), 1);
        assert!(left[0].starts_with("icons/big.png "), "{left:?}");

        let plain = plugin("row-icons-none", r#""tabs.read""#);
        plain.write("icons/row.png", b"row");
        let (icons, left) = read(&plain.0, &Catalog).unwrap().row_icons;
        assert!(icons.is_empty() && left.is_empty());
    }

    #[test]
    fn a_sensitive_capability_gets_a_dedicated_host() {
        let dir = plugin("sensitive", r#""credentials.fill""#);
        let spec = read(&dir.0, &Catalog).unwrap().spec.unwrap();
        assert_eq!(spec.kind, HostKind::Dedicated);
    }

    #[test]
    fn a_missing_file_is_named() {
        let dir = plugin("missing", "");
        std::fs::remove_file(dir.0.join("img/icon.png")).unwrap();
        let error = read(&dir.0, &Catalog).unwrap_err();
        assert!(error.contains("img/icon.png"), "{error}");
        let dir = plugin("no-manifest", "");
        std::fs::remove_file(dir.0.join(MANIFEST)).unwrap();
        let error = read(&dir.0, &Catalog).unwrap_err();
        assert!(error.contains(MANIFEST), "{error}");
    }

    #[test]
    fn an_invalid_manifest_is_refused_with_the_parsers_reason() {
        let dir = plugin("invalid", r#""no.such.capability""#);
        let error = read(&dir.0, &Catalog).unwrap_err();
        assert!(error.contains("no.such.capability"), "{error}");
    }

    #[test]
    fn symbolic_links_are_refused_at_every_step() {
        let outside = Dir::new("outside");
        outside.write("logic.wasm", b"\0asm\x01\0\0\0");
        outside.write("img/icon.png", b"\x89PNG");
        outside.write(MANIFEST, manifest("").as_bytes());

        // The file itself is a link out of the directory.
        let dir = plugin("link-file", "");
        std::fs::remove_file(dir.0.join("logic.wasm")).unwrap();
        symlink(outside.0.join("logic.wasm"), dir.0.join("logic.wasm")).unwrap();
        let error = read(&dir.0, &Catalog).unwrap_err();
        assert!(error.contains("symbolic link"), "{error}");

        // A directory on the way is a link.
        let dir = plugin("link-dir", "");
        std::fs::remove_dir_all(dir.0.join("img")).unwrap();
        symlink(outside.0.join("img"), dir.0.join("img")).unwrap();
        let error = read(&dir.0, &Catalog).unwrap_err();
        assert!(error.contains("symbolic link"), "{error}");

        // The manifest is a link.
        let dir = plugin("link-manifest", "");
        std::fs::remove_file(dir.0.join(MANIFEST)).unwrap();
        symlink(outside.0.join(MANIFEST), dir.0.join(MANIFEST)).unwrap();
        let error = read(&dir.0, &Catalog).unwrap_err();
        assert!(error.contains("symbolic link"), "{error}");

        // A link inside the directory, to a file inside it, is refused too.
        let dir = plugin("link-inside", "");
        std::fs::rename(dir.0.join("logic.wasm"), dir.0.join("real.wasm")).unwrap();
        symlink(dir.0.join("real.wasm"), dir.0.join("logic.wasm")).unwrap();
        let error = read(&dir.0, &Catalog).unwrap_err();
        assert!(error.contains("symbolic link"), "{error}");
    }

    #[test]
    fn the_directory_itself_may_be_a_link() {
        let dir = plugin("target", "");
        let link = Dir::new("link-root");
        std::fs::remove_dir(&link.0).unwrap();
        symlink(&dir.0, &link.0).unwrap();
        assert!(read(&link.0, &Catalog).is_ok());
        std::fs::remove_file(&link.0).unwrap();
    }

    #[test]
    fn files_over_the_package_limits_are_refused() {
        let dir = plugin("large-icon", "");
        dir.write("img/icon.png", &vec![0; MAX_ICON + 1]);
        let error = read(&dir.0, &Catalog).unwrap_err();
        assert!(error.contains("larger than"), "{error}");

        let dir = plugin("icon-at-limit", "");
        dir.write("img/icon.png", &vec![0; MAX_ICON]);
        assert!(read(&dir.0, &Catalog).is_ok());

        let dir = plugin("large-module", "");
        dir.write("logic.wasm", &vec![0; MAX_FILE + 1]);
        let error = read(&dir.0, &Catalog).unwrap_err();
        assert!(error.contains("larger than"), "{error}");
    }

    #[test]
    fn a_directory_where_a_file_is_expected_is_refused() {
        let dir = plugin("dir-module", "");
        std::fs::remove_file(dir.0.join("logic.wasm")).unwrap();
        std::fs::create_dir(dir.0.join("logic.wasm")).unwrap();
        let error = read(&dir.0, &Catalog).unwrap_err();
        assert!(error.contains("logic.wasm"), "{error}");
    }
}
