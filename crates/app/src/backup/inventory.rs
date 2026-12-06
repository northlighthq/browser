//! What the profile's own state is, file by file, and how each file is checked
//! (ADR 0049). One table for local snapshots and backups alike: a new state file is one
//! more [`Kind`] here.
//!
//! The profile is writable by any program of the user, and a backup file comes from
//! anywhere, so every file that has a parser is checked with the parser the browser
//! itself loads it with; sealed files and plugin packages are checked when they are
//! used (the vault's authentication, the package signature) and here only for size.
//! Pure: no I/O.

use super::format::{EntryName, MAX_ENTRY};
use crate::security::permissions::Decisions;

/// What a file of the profile's state is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `settings.json` (`settings::parse`).
    Settings,
    /// `site-permissions.json` (`permissions::Decisions::from_file`).
    SitePermissions,
    /// `plugins/installed.json`, the install records.
    Records,
    /// `plugins/marketplaces.json`.
    Marketplaces,
    /// `plugins/<id>/config.json`, a plugin's kept settings values.
    PluginConfig,
    /// `plugins/<id>/store.json`, a plugin's kept `local` store.
    PluginStore,
    /// `vault/<id>.keyring`, a keyring file whose id must match its name.
    Keyring,
    /// Anything else under a root a backup holds: sealed files (keyring labels, saved
    /// logins and what goes with them, protected containers' states and site data, the
    /// plugin-set seal and sealed grants) and plugin packages. Authenticated when used.
    Opaque,
}

impl Kind {
    /// Whether local snapshots keep this kind (see the module documentation of
    /// `snapshots` for why sealed files and keyrings are left out).
    pub fn snapshotted(self) -> bool {
        matches!(
            self,
            Kind::Settings
                | Kind::SitePermissions
                | Kind::Records
                | Kind::Marketplaces
                | Kind::PluginConfig
                | Kind::PluginStore
        )
    }

    /// The largest file of this kind that is read: the limit the browser's own reader
    /// applies, or a backup entry's.
    pub fn max_len(self) -> u64 {
        match self {
            // `settings.json` has no reader limit of its own; 500 bookmarks of 4 KiB
            // addresses are its bulk.
            Kind::Settings => 8 * 1024 * 1024,
            Kind::SitePermissions => crate::security::permissions::MAX_FILE_BYTES as u64,
            Kind::Records => plugins::install::records::MAX_FILE as u64,
            Kind::Marketplaces => plugins::install::marketplaces::MAX_FILE as u64,
            Kind::PluginConfig | Kind::PluginStore => MAX_KEPT,
            Kind::Keyring => vault::MAX_FILE_LEN as u64,
            Kind::Opaque => MAX_ENTRY,
        }
    }
}

/// The largest kept plugin file read (`shell::plugin_hosts`, a 16 MiB store as JSON).
pub const MAX_KEPT: u64 = 64 * 1024 * 1024;

/// What `name` is, or why it cannot be part of the profile's state: a plugin directory
/// that is not a plugin id, a file directly in `plugins/` or `vault/` the browser never
/// writes there.
pub fn kind_of(name: &EntryName) -> Result<Kind, String> {
    let parts: Vec<&str> = name.components().collect();
    let refuse = || Err(format!("{name} is not a file of a profile's state"));
    Ok(match parts.as_slice() {
        ["settings.json"] => Kind::Settings,
        ["site-permissions.json"] => Kind::SitePermissions,
        ["plugins", "installed.json"] => Kind::Records,
        ["plugins", "marketplaces.json"] => Kind::Marketplaces,
        ["plugins", crate::installed::SEAL] => Kind::Opaque,
        // Proved by the seal, which it travels with (ADR 0067).
        ["plugins", crate::installed::SEALED_RECORDS] => Kind::Opaque,
        ["plugins", _] => return refuse(),
        ["plugins", id, file] => {
            if package::manifest::check_id(id).is_err() {
                return refuse();
            }
            match *file {
                "config.json" => Kind::PluginConfig,
                "store.json" => Kind::PluginStore,
                _ => Kind::Opaque,
            }
        }
        ["vault", file] => match file.strip_suffix(".keyring") {
            Some(_) => Kind::Keyring,
            None => Kind::Opaque,
        },
        ["vault", ..] => return refuse(),
        _ => Kind::Opaque,
    })
}

/// Checks the bytes of `name` (of `kind`) with the parser the browser loads it with.
/// The error says why, never what the file holds.
pub fn validate(name: &EntryName, kind: Kind, bytes: &[u8]) -> Result<(), String> {
    if bytes.len() as u64 > kind.max_len() {
        return Err(format!(
            "it is larger than the {} bytes the browser reads",
            kind.max_len()
        ));
    }
    let text = || std::str::from_utf8(bytes).map_err(|_| "it is not UTF-8 text".to_string());
    match kind {
        Kind::Settings => crate::settings::parse(text()?).map(|_| ()),
        Kind::SitePermissions => Decisions::from_file(text()?, |_| true).map(|_| ()),
        Kind::Records => plugins::install::records::parse(bytes).map(|_| ()),
        Kind::Marketplaces => plugins::install::marketplaces::parse(bytes).map(|_| ()),
        Kind::PluginConfig => plugins::settings::Kept::parse(bytes)
            .map(|_| ())
            .map_err(|e| e.0),
        Kind::PluginStore => {
            let quota = u64::from(*package::manifest::QUOTA_MIB.end()) * 1024 * 1024;
            plugins::store::Store::decode(bytes, quota).map(|_| ())
        }
        Kind::Keyring => {
            let keyring = vault::Keyring::parse(bytes).map_err(|e| e.to_string())?;
            let stem = name
                .as_str()
                .strip_prefix("vault/")
                .and_then(|f| f.strip_suffix(".keyring"))
                .unwrap_or_default();
            if keyring.id().to_string() != stem {
                return Err("it holds another keyring than its name says".to_string());
            }
            Ok(())
        }
        Kind::Opaque => Ok(()),
    }
}

/// Checks `name` and its bytes in one step: the name names a state file and the bytes
/// are what its parser accepts.
pub fn check(name: &EntryName, bytes: &[u8]) -> Result<Kind, String> {
    let kind = kind_of(name)?;
    validate(name, kind, bytes).map_err(|e| format!("{name}: {e}"))?;
    Ok(kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(n: &str) -> EntryName {
        EntryName::parse(n).unwrap()
    }

    #[test]
    fn every_state_file_has_its_kind() {
        for (n, kind) in [
            ("settings.json", Kind::Settings),
            ("site-permissions.json", Kind::SitePermissions),
            ("plugins/installed.json", Kind::Records),
            ("plugins/marketplaces.json", Kind::Marketplaces),
            ("plugins/seal", Kind::Opaque),
            ("plugins/sealed_records.json", Kind::Opaque),
            ("plugins/org.example.a/grants.revoked", Kind::Opaque),
            ("plugins/org.example.a/config.json", Kind::PluginConfig),
            ("plugins/org.example.a/store.json", Kind::PluginStore),
            ("plugins/org.example.a/grants.sealed", Kind::Opaque),
            ("plugins/org.example.a/1.2.0.package", Kind::Opaque),
            (
                "vault/0123456789abcdef0123456789abcdef.keyring",
                Kind::Keyring,
            ),
            (
                "vault/0123456789abcdef0123456789abcdef.labels",
                Kind::Opaque,
            ),
            ("passwords/keyring", Kind::Opaque),
            ("sealed/k.container-3.state", Kind::Opaque),
            ("session/key", Kind::Opaque),
            ("session/current", Kind::Opaque),
            ("session/waiting-2", Kind::Opaque),
        ] {
            assert_eq!(kind_of(&name(n)), Ok(kind), "{n}");
        }
    }

    #[test]
    fn files_the_browser_never_writes_there_are_refused() {
        for n in [
            "plugins/stray.json",
            "plugins/Not An Id/config.json",
            "plugins/a/config.json",
            "vault/a/b",
        ] {
            if let Ok(parsed) = EntryName::parse(n) {
                assert!(kind_of(&parsed).is_err(), "{n}");
            }
        }
    }

    #[test]
    fn only_plain_state_files_are_snapshotted() {
        let snapshotted: Vec<Kind> = [
            Kind::Settings,
            Kind::SitePermissions,
            Kind::Records,
            Kind::Marketplaces,
            Kind::PluginConfig,
            Kind::PluginStore,
            Kind::Keyring,
            Kind::Opaque,
        ]
        .into_iter()
        .filter(|k| k.snapshotted())
        .collect();
        assert!(!snapshotted.contains(&Kind::Keyring));
        assert!(!snapshotted.contains(&Kind::Opaque));
        assert_eq!(snapshotted.len(), 6);
    }

    #[test]
    fn files_are_checked_with_the_browsers_own_parsers() {
        let ok = |n: &str, b: &[u8]| check(&name(n), b);
        assert_eq!(
            ok("settings.json", br#"{"light":true}"#),
            Ok(Kind::Settings)
        );
        assert!(ok("settings.json", b"{").is_err());
        assert!(ok("settings.json", br#"{"history":[]}"#).is_err());
        assert!(ok("settings.json", &[0xff, 0xfe]).is_err());
        let empty = Decisions::default().to_file(|_| true);
        assert_eq!(
            ok("site-permissions.json", empty.as_bytes()),
            Ok(Kind::SitePermissions)
        );
        assert!(ok("site-permissions.json", b"not json").is_err());
        assert!(ok("plugins/installed.json", b"{").is_err());
        assert!(ok("plugins/marketplaces.json", b"{").is_err());
        assert!(ok("plugins/org.example.a/config.json", b"{").is_err());
        assert!(ok("plugins/org.example.a/store.json", b"{").is_err());
        // Sealed files are authenticated when used, so any bytes pass here.
        assert!(ok("sealed/k.container-3.state", b"anything").is_ok());
    }

    #[test]
    fn a_keyring_file_must_hold_the_keyring_its_name_says() {
        use vault::{OsRandom, Password, Zeroizing};
        let mut random = OsRandom;
        let mut password = Password::new(Zeroizing::new("keyring-name-check".into()));
        let keyring = vault::Keyring::create(&mut random, &mut password).unwrap();
        let bytes = keyring.to_bytes();
        let right = format!("vault/{}.keyring", keyring.id());
        assert_eq!(check(&name(&right), &bytes), Ok(Kind::Keyring));
        let wrong = name("vault/0123456789abcdef0123456789abcdef.keyring");
        assert!(check(&wrong, &bytes).is_err());
        assert!(check(&name(&right), &bytes[..bytes.len() - 1]).is_err());
    }

    #[test]
    fn files_larger_than_their_reader_takes_are_refused() {
        let big = vec![b' '; Kind::SitePermissions.max_len() as usize + 1];
        assert!(check(&name("site-permissions.json"), &big).is_err());
    }
}
