//! Pieces of the interface a plugin may replace (ADR 0032), and the user's consent to
//! each replacement.
//!
//! A plugin names the pieces it replaces in its manifest (`replaces`); the browser
//! replaces a piece only after the user accepted that piece, by name, for that plugin.
//! Everything else stays the browser's. The catalog is closed and graded like the
//! capabilities: trust pieces show facts the user relies on for safety (the address,
//! the lock, prompts, passwords) and are asked for one by one, with more weight.
//!
//! Consent is kept in the profile's settings, which any program of the user can write;
//! it is read back through [`Consent::restore`], which drops what it does not know.
//! Nothing here can make the browser replace a piece by itself: [`Consent::replaced`]
//! is the only answer to "which pieces does this plugin draw", and safe mode
//! (`--safe-mode`) or turning replacements off makes it empty.

use std::collections::BTreeMap;
use std::fmt;

/// A piece of the interface a plugin may replace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Piece {
    /// The tab list or a tab strip.
    TabList,
    /// Tab groups' headers and their menus.
    Groups,
    /// The workspace switcher and the workspaces sheet.
    Workspaces,
    /// Panels in the sidebar.
    SidebarPanels,
    /// The sidebar's footer.
    Footer,
    /// The new tab page.
    NewTabPage,
    /// The downloads sheet.
    Downloads,
    /// Context menus' content and look.
    Menus,
    /// The find bar.
    FindBar,
    /// The plugin's own sections of the settings.
    SettingsSections,
    /// The look of the window's controls.
    WindowControls,
    /// The look of error pages.
    ErrorPages,
    /// The address bar: the omnibox and its suggestions.
    Omnibox,
    /// The lock and site cards.
    SiteCards,
    /// Permission requests and page dialogs.
    Prompts,
    /// Saved passwords: the save card, the login dropdown, the keyring prompts.
    Passwords,
    /// The look of the hold-to-confirm sheet.
    HoldToConfirm,
    /// The look of the indicator shown while an agent acts.
    AgentIndicator,
}

/// How much a replaced piece could mislead the user, which decides how consent is
/// asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Grade {
    /// Listed together on the install card.
    Ordinary,
    /// Shows facts the user relies on for safety: asked for one by one, each with its
    /// own sentence and a hold-to-confirm.
    Trust,
}

impl Piece {
    /// Every piece, ordinary ones first.
    pub const ALL: [Piece; 18] = [
        Piece::TabList,
        Piece::Groups,
        Piece::Workspaces,
        Piece::SidebarPanels,
        Piece::Footer,
        Piece::NewTabPage,
        Piece::Downloads,
        Piece::Menus,
        Piece::FindBar,
        Piece::SettingsSections,
        Piece::WindowControls,
        Piece::ErrorPages,
        Piece::Omnibox,
        Piece::SiteCards,
        Piece::Prompts,
        Piece::Passwords,
        Piece::HoldToConfirm,
        Piece::AgentIndicator,
    ];

    /// The name manifests and the settings write it with.
    pub fn name(self) -> &'static str {
        match self {
            Piece::TabList => "tab_list",
            Piece::Groups => "groups",
            Piece::Workspaces => "workspaces",
            Piece::SidebarPanels => "sidebar_panels",
            Piece::Footer => "footer",
            Piece::NewTabPage => "new_tab_page",
            Piece::Downloads => "downloads",
            Piece::Menus => "menus",
            Piece::FindBar => "find_bar",
            Piece::SettingsSections => "settings_sections",
            Piece::WindowControls => "window_controls",
            Piece::ErrorPages => "error_pages",
            Piece::Omnibox => "omnibox",
            Piece::SiteCards => "site_cards",
            Piece::Prompts => "prompts",
            Piece::Passwords => "passwords",
            Piece::HoldToConfirm => "hold_to_confirm",
            Piece::AgentIndicator => "agent_indicator",
        }
    }

    /// The piece named `name`, written exactly as [`Piece::name`] writes it.
    pub fn from_name(name: &str) -> Option<Piece> {
        Piece::ALL.into_iter().find(|p| p.name() == name)
    }

    pub fn grade(self) -> Grade {
        match self {
            Piece::Omnibox
            | Piece::SiteCards
            | Piece::Prompts
            | Piece::Passwords
            | Piece::HoldToConfirm
            | Piece::AgentIndicator => Grade::Trust,
            _ => Grade::Ordinary,
        }
    }
}

impl fmt::Display for Piece {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The longest plugin id kept in the settings, in bytes: a manifest's id limit, so
/// that a longer one, which no plugin can have, is dropped when read.
const MAX_PLUGIN_ID: usize = 128;

/// The most plugins whose consent is kept; more is not a list a user built.
pub const MAX_PLUGINS: usize = 256;

/// The user's consent to replacements: whether they are on, and per plugin id the
/// pieces the user accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Consent {
    enabled: bool,
    accepted: BTreeMap<String, Vec<Piece>>,
}

impl Default for Consent {
    /// Replacements on, none accepted: nothing is replaced.
    fn default() -> Self {
        Consent {
            enabled: true,
            accepted: BTreeMap::new(),
        }
    }
}

impl Consent {
    /// Reads consent back from the settings: `enabled`, and the accepted pieces by
    /// plugin id as names. Unknown pieces, repeated ones, over-long plugin ids and
    /// plugins past [`MAX_PLUGINS`] are dropped with a warning each.
    pub fn restore(enabled: bool, saved: &BTreeMap<String, Vec<String>>) -> (Consent, Vec<String>) {
        let mut warnings = Vec::new();
        let mut accepted = BTreeMap::new();
        for (plugin, names) in saved {
            if plugin.is_empty() || plugin.len() > MAX_PLUGIN_ID {
                warnings.push(format!(
                    "ignoring replacements accepted for a plugin id of {} bytes",
                    plugin.len()
                ));
                continue;
            }
            if accepted.len() >= MAX_PLUGINS {
                warnings.push(format!(
                    "ignoring replacements accepted for more than {MAX_PLUGINS} plugins"
                ));
                break;
            }
            let mut pieces: Vec<Piece> = Vec::new();
            for name in names {
                match Piece::from_name(name) {
                    Some(piece) if !pieces.contains(&piece) => pieces.push(piece),
                    Some(_) => {}
                    None => warnings.push(format!(
                        "ignoring the replaced piece {} accepted for {}: it is not a piece of the interface",
                        shown(name),
                        shown(plugin)
                    )),
                }
            }
            if !pieces.is_empty() {
                pieces.sort();
                accepted.insert(plugin.clone(), pieces);
            }
        }
        (Consent { enabled, accepted }, warnings)
    }

    /// The accepted pieces by plugin id, as the settings keep them.
    pub fn saved(&self) -> BTreeMap<String, Vec<String>> {
        self.accepted
            .iter()
            .map(|(plugin, pieces)| {
                let names = pieces.iter().map(|p| p.name().to_string()).collect();
                (plugin.clone(), names)
            })
            .collect()
    }

    /// Replacements are on (the escape chord offers to turn them off).
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// The pieces `plugin` draws instead of the browser: those its manifest declares
    /// (`declared`) that the user accepted for it. None in safe mode or while
    /// replacements are off.
    pub fn replaced(&self, plugin: &str, declared: &[Piece], safe_mode: bool) -> Vec<Piece> {
        if safe_mode || !self.enabled {
            return Vec::new();
        }
        let Some(accepted) = self.accepted.get(plugin) else {
            return Vec::new();
        };
        let mut pieces: Vec<Piece> = declared
            .iter()
            .copied()
            .filter(|p| accepted.contains(p))
            .collect();
        pieces.sort();
        pieces.dedup();
        pieces
    }

    /// The pieces `plugin` declares that the user has not accepted: what its install
    /// card, or the card of an update that adds pieces, asks about.
    pub fn pending(&self, plugin: &str, declared: &[Piece]) -> Vec<Piece> {
        let accepted = self.accepted.get(plugin);
        let mut pieces: Vec<Piece> = declared
            .iter()
            .copied()
            .filter(|p| !accepted.is_some_and(|a| a.contains(p)))
            .collect();
        pieces.sort();
        pieces.dedup();
        pieces
    }

    /// Records that the user accepted `piece` for `plugin`, and takes it from any other
    /// plugin it was accepted for: one piece of the interface has one drawer. Refused
    /// past [`MAX_PLUGINS`] plugins.
    pub fn accept(&mut self, plugin: &str, piece: Piece) -> Result<(), String> {
        if !self.accepted.contains_key(plugin) && self.accepted.len() >= MAX_PLUGINS {
            return Err(format!(
                "cannot accept a replacement: consent is kept for {MAX_PLUGINS} plugins at most"
            ));
        }
        let others: Vec<String> = self
            .accepted
            .iter()
            .filter(|(other, pieces)| *other != plugin && pieces.contains(&piece))
            .map(|(other, _)| other.clone())
            .collect();
        for other in others {
            self.revoke(&other, piece);
        }
        let pieces = self.accepted.entry(plugin.to_string()).or_default();
        if !pieces.contains(&piece) {
            pieces.push(piece);
            pieces.sort();
        }
        Ok(())
    }

    /// Takes back the user's consent to `piece` for `plugin`: the browser draws it again.
    pub fn revoke(&mut self, plugin: &str, piece: Piece) {
        if let Some(pieces) = self.accepted.get_mut(plugin) {
            pieces.retain(|p| *p != piece);
            if pieces.is_empty() {
                self.accepted.remove(plugin);
            }
        }
    }

    /// Keeps the consent of `plugin` to the pieces its manifest still declares
    /// (`declared`), after an update: a piece it dropped and later declares again is
    /// asked about again.
    pub fn keep_declared(&mut self, plugin: &str, declared: &[Piece]) {
        if let Some(pieces) = self.accepted.get_mut(plugin) {
            pieces.retain(|p| declared.contains(p));
            if pieces.is_empty() {
                self.accepted.remove(plugin);
            }
        }
    }
}

/// Text from the settings file as a warning shows it: quoted, escaped, and cut short,
/// since any program of the user can write that file.
pub(crate) fn shown(text: &str) -> String {
    const MAX: usize = 64;
    let cut: String = text.chars().take(MAX).collect();
    if cut.len() < text.len() {
        format!("{cut:?}…")
    } else {
        format!("{cut:?}")
    }
}

#[cfg(test)]
mod tests;
