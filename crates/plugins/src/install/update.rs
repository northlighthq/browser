//! Update decisions (`docs/plugins/packages.md`, sections 3.1 and 7): whether a package
//! may replace an installed plugin, and whether the user must consent first.
//!
//! In order: the package is about the same plugin id; its version is strictly higher
//! (waived for "Roll back" to the version kept for it, once); its key is the pinned key
//! or one the pinned key handed the plugin over to through a rotation chain
//! (`package::rotation::accept_key`, never waived); then what it asks for is compared
//! with what is installed. Added capabilities, hosts, sites, replaced pieces or a
//! higher memory limit wait for the user's consent through the install card; grants of
//! capabilities the new version no longer lists are revoked silently.

use super::records::{Previous, Record};
use package::container::Package;
use package::key::PublicKey;
use package::manifest::{Capability as Listed, Manifest, Site, Sites};
use package::rotation::{KeyDecision, accept_key};
use std::collections::BTreeSet;

/// What replaces the installed version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A newer version.
    Update,
    /// The version kept for "Roll back".
    Rollback,
}

/// What an update asks for that the installed version did not have.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Diff {
    /// Capabilities and `net:` hosts not listed before, as the manifest names them.
    pub capabilities: Vec<String>,
    /// Capabilities listed before as optional and now required, but not granted.
    pub now_required: Vec<String>,
    /// Sites added to a capability's scope (`all sites` when it became every site).
    pub sites: Vec<String>,
    /// Pieces of the interface it now replaces.
    pub pieces: Vec<String>,
    /// The memory limit, old and new, when it went up.
    pub memory_mib: Option<(u32, u32)>,
}

impl Diff {
    pub fn is_empty(&self) -> bool {
        *self == Diff::default()
    }

    /// One line per difference, for the plugin's page and the status area.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for c in &self.capabilities {
            lines.push(format!("asks for {c}"));
        }
        for c in &self.now_required {
            lines.push(format!("requires {c}"));
        }
        for s in &self.sites {
            lines.push(format!("reaches {s}"));
        }
        for p in &self.pieces {
            lines.push(format!("replaces {p}"));
        }
        if let Some((old, new)) = self.memory_mib {
            lines.push(format!("uses up to {new} MiB instead of {old} MiB"));
        }
        lines
    }
}

/// The decision about a package that would replace an installed plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub key: KeyDecision,
    /// Empty: apply it. Otherwise the user decides through the install card.
    pub diff: Diff,
    /// Grants to revoke, as the manifest named them: capabilities no longer listed.
    pub revoke: Vec<String>,
}

/// Decides whether `package`, whose manifest is `candidate`, may replace the installed
/// `installed` plugin pinned to `pinned` and holding `granted` (non-sensitive grants
/// and sensitive ones alike, by name). Fails with the reason when it may not.
pub fn decide(
    kind: Kind,
    installed: &Manifest,
    pinned: &PublicKey,
    granted: &BTreeSet<String>,
    candidate: &Manifest,
    package: &Package<'_>,
) -> Result<Decision, String> {
    if candidate.id != installed.id {
        return Err(format!(
            "the package is {}, not {}",
            candidate.id, installed.id
        ));
    }
    if kind == Kind::Update && candidate.version <= installed.version {
        return Err(if candidate.version == installed.version {
            format!("version {} is installed already", installed.version)
        } else {
            format!(
                "version {} is older than the installed {}; only Roll back goes back",
                candidate.version, installed.version
            )
        });
    }
    let key = accept_key(pinned, &installed.id, package).map_err(|e| {
        format!("the package is not signed by the publisher of the installed plugin: {e}")
    })?;

    let names = |m: &Manifest| -> BTreeSet<String> {
        m.required
            .iter()
            .chain(&m.optional)
            .map(ToString::to_string)
            .collect()
    };
    let before = names(installed);
    let after = names(candidate);
    let mut diff = Diff {
        capabilities: after.difference(&before).cloned().collect(),
        ..Diff::default()
    };
    let installed_optional: BTreeSet<String> =
        installed.optional.iter().map(ToString::to_string).collect();
    diff.now_required = candidate
        .required
        .iter()
        .map(ToString::to_string)
        .filter(|c| installed_optional.contains(c) && !granted.contains(c))
        .collect();
    diff.sites = added_sites(
        installed.automation_sites.as_ref(),
        candidate.automation_sites.as_ref(),
    );
    let pieces_before: BTreeSet<&String> = installed.replaces.iter().collect();
    diff.pieces = candidate
        .replaces
        .iter()
        .filter(|p| !pieces_before.contains(p))
        .cloned()
        .collect();
    let memory = |m: &Manifest| m.logic.as_ref().map_or(0, |l| l.memory_mib);
    if memory(candidate) > memory(installed) && installed.logic.is_some() {
        diff.memory_mib = Some((memory(installed), memory(candidate)));
    }
    let revoke = granted
        .iter()
        .filter(|g| !after.contains(*g))
        .cloned()
        .collect();
    Ok(Decision { key, diff, revoke })
}

fn site(site: &Site) -> String {
    match site {
        Site::Host(host) => host.clone(),
        Site::Under(host) => format!("*.{host}"),
    }
}

/// Sites in `after` that `before` did not cover.
fn added_sites(before: Option<&Sites>, after: Option<&Sites>) -> Vec<String> {
    match (before, after) {
        (_, None) | (Some(Sites::All), _) => Vec::new(),
        (_, Some(Sites::All)) => vec!["all sites".to_string()],
        (None, Some(Sites::Listed(new))) => new.iter().map(site).collect(),
        (Some(Sites::Listed(old)), Some(Sites::Listed(new))) => {
            new.iter().filter(|s| !old.contains(s)).map(site).collect()
        }
    }
}

/// The record after `kind` replaced `old` with `version` (package digest `sha256`,
/// signed by `key`) at `now`, keeping `grants`. An update keeps the replaced version
/// for "Roll back"; a rollback keeps nothing, so it can be done once. The protected
/// containers allowed for it are kept only while `grants` keep `containers.protected`,
/// so that granting it again later opens none.
pub fn next_record(
    old: &Record,
    kind: Kind,
    version: &str,
    sha256: &str,
    key: &PublicKey,
    grants: BTreeSet<String>,
    now: i64,
) -> Record {
    let previous = match kind {
        Kind::Update => Some(Previous {
            version: old.version.clone(),
            package_sha256: old.package_sha256.clone(),
        }),
        Kind::Rollback => None,
    };
    let containers = if grants.contains("containers.protected") {
        old.containers.clone()
    } else {
        BTreeSet::new()
    };
    Record {
        version: version.to_string(),
        key: key.to_hex(),
        package_sha256: sha256.to_string(),
        updated: now.max(old.installed),
        grants,
        previous,
        containers,
        ..old.clone()
    }
}

/// Grant names a manifest lists, for the grants an install may keep.
pub fn listed(manifest: &Manifest) -> BTreeSet<String> {
    manifest
        .required
        .iter()
        .chain(&manifest.optional)
        .map(|c| match c {
            Listed::Net(host) => format!("net:{host}"),
            Listed::Named(name) => name.clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests;
