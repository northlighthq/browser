//! "Pause on this site" (ADR 0035): the sites where the user stopped a plugin from
//! changing pages. A paused plugin's filter lists, request rules, style sheets and
//! content scripts do nothing in a page whose top-level document is on that site, from
//! the page's next load; everywhere else they apply as granted.
//!
//! A site is one exact host, lowercase and without a trailing dot, as the shield keys
//! its own per-site choices ("allow ads on this site"): pausing a plugin on
//! `mail.example` leaves it on `www.example`. Frames take the site of their page's
//! top-level document, so a paused plugin's scripts do not run in a frame of another
//! site inside a paused page either.
//!
//! The choices are kept in the settings as text and read back through
//! [`Paused::restore`], which drops what no browser would write with a warning each.

use crate::pieces::shown;
use std::collections::{BTreeMap, BTreeSet};

/// The longest plugin id kept, in bytes: a manifest's id limit.
const MAX_PLUGIN_ID: usize = 128;

/// The most plugins with paused sites that are kept.
pub const MAX_PLUGINS: usize = 256;

/// The most sites one plugin is paused on; more is not a list a user built by hand.
pub const MAX_SITES: usize = 1000;

/// The longest host name (RFC 1035's 253 characters, plus brackets for IPv6).
const MAX_HOST: usize = 255;

/// The user's paused sites, per plugin id.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Paused {
    sites: BTreeMap<String, BTreeSet<String>>,
}

/// `host` as a pause keeps it: lowercase, without a trailing dot; `None` when it is
/// not a host name or address (empty, too long, or characters no host has).
pub fn site_key(host: &str) -> Option<String> {
    let host = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
    let ipv6 = host.starts_with('[')
        && host.ends_with(']')
        && host.len() > 2
        && host[1..host.len() - 1]
            .chars()
            .all(|c| c.is_ascii_hexdigit() || matches!(c, ':' | '.'));
    let name = !host.starts_with('.') && !host.contains("..") && host.chars().all(allowed);
    (!host.is_empty() && host.len() <= MAX_HOST && (ipv6 || name)).then_some(host)
}

impl Paused {
    /// Reads the choices back from the settings: sites by plugin id. Over-long or empty
    /// plugin ids, sites that are not host names, repeated sites and anything past
    /// [`MAX_PLUGINS`] and [`MAX_SITES`] are dropped, with a warning each.
    pub fn restore(saved: &BTreeMap<String, Vec<String>>) -> (Paused, Vec<String>) {
        let mut warnings = Vec::new();
        let mut sites = BTreeMap::new();
        for (plugin, hosts) in saved {
            if plugin.is_empty() || plugin.len() > MAX_PLUGIN_ID {
                warnings.push(format!(
                    "ignoring paused sites of a plugin id of {} bytes",
                    plugin.len()
                ));
                continue;
            }
            if sites.len() >= MAX_PLUGINS {
                warnings.push(format!(
                    "ignoring paused sites of more than {MAX_PLUGINS} plugins"
                ));
                break;
            }
            let mut kept = BTreeSet::new();
            for host in hosts {
                match site_key(host) {
                    Some(_) if kept.len() >= MAX_SITES => {
                        warnings.push(format!(
                            "ignoring sites past the first {MAX_SITES} where {} is paused",
                            shown(plugin)
                        ));
                        break;
                    }
                    Some(key) => {
                        kept.insert(key);
                    }
                    None => warnings.push(format!(
                        "ignoring the paused site {} of {}: it is not a host name",
                        shown(host),
                        shown(plugin)
                    )),
                }
            }
            if !kept.is_empty() {
                sites.insert(plugin.clone(), kept);
            }
        }
        (Paused { sites }, warnings)
    }

    /// The paused sites by plugin id, as the settings keep them.
    pub fn saved(&self) -> BTreeMap<String, Vec<String>> {
        self.sites
            .iter()
            .map(|(plugin, hosts)| (plugin.clone(), hosts.iter().cloned().collect()))
            .collect()
    }

    /// Pauses `plugin` on `host`. Refused for a host that is not one, and past
    /// [`MAX_PLUGINS`] or [`MAX_SITES`].
    pub fn pause(&mut self, plugin: &str, host: &str) -> Result<(), String> {
        let key = site_key(host).ok_or_else(|| format!("{} is not a site", shown(host)))?;
        if plugin.is_empty() || plugin.len() > MAX_PLUGIN_ID {
            return Err(format!("{} is not a plugin id", shown(plugin)));
        }
        if !self.sites.contains_key(plugin) && self.sites.len() >= MAX_PLUGINS {
            return Err(format!(
                "cannot pause: paused sites are kept for {MAX_PLUGINS} plugins at most"
            ));
        }
        let hosts = self.sites.entry(plugin.to_string()).or_default();
        if !hosts.contains(&key) && hosts.len() >= MAX_SITES {
            return Err(format!(
                "cannot pause: a plugin is paused on {MAX_SITES} sites at most"
            ));
        }
        hosts.insert(key);
        Ok(())
    }

    /// Lets `plugin` act on `host` again; nothing when it was not paused there.
    pub fn resume(&mut self, plugin: &str, host: &str) {
        let Some(key) = site_key(host) else {
            return;
        };
        if let Some(hosts) = self.sites.get_mut(plugin) {
            hosts.remove(&key);
            if hosts.is_empty() {
                self.sites.remove(plugin);
            }
        }
    }

    /// Whether `plugin` is paused on `host`.
    pub fn is_paused(&self, plugin: &str, host: &str) -> bool {
        site_key(host).is_some_and(|key| self.sites.get(plugin).is_some_and(|h| h.contains(&key)))
    }

    /// The sites `plugin` is paused on, in order.
    pub fn sites_of(&self, plugin: &str) -> Vec<String> {
        self.sites
            .get(plugin)
            .map(|hosts| hosts.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// The plugins paused on `host`.
    pub fn plugins_at(&self, host: &str) -> BTreeSet<String> {
        let Some(key) = site_key(host) else {
            return BTreeSet::new();
        };
        self.sites
            .iter()
            .filter(|(_, hosts)| hosts.contains(&key))
            .map(|(plugin, _)| plugin.clone())
            .collect()
    }

    /// The plugins paused per site, for lookups by the page's site on every request.
    pub fn by_site(&self) -> BTreeMap<String, BTreeSet<String>> {
        let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (plugin, hosts) in &self.sites {
            for host in hosts {
                out.entry(host.clone()).or_default().insert(plugin.clone());
            }
        }
        out
    }
}

#[cfg(test)]
mod tests;
