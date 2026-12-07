//! The diagnostics report a tester copies into a bug report (Settings, Advanced,
//! Diagnostics): which build runs, how it was installed, and what of the system the
//! browser's features depend on.
//!
//! What goes in is decided here, from [`Facts`] whose fields can only hold what the
//! report may show: versions, yes or no, counts, and short names cleaned by [`clean`].
//! None of them can hold a path, an address, an account or a key, so the report names
//! no file of the user's (the profile's path holds the user name), no page, no history,
//! no sync identifier and no key; plugin ids appear only when the user asks for them.
//! Pure: `shell::diagnostics` reads the system on a worker thread and hands the facts
//! in.

use crate::updates::InstallKind;

/// Most characters kept of a name read from the system (a distribution's name, a
/// desktop's, a plugin id).
pub const MAX_NAME: usize = 80;

/// Everything the report says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    pub build: Build,
    pub run: Run,
    /// What was read of the system, or why nothing was (another platform).
    pub system: Result<System, String>,
    pub plugins: Plugins,
}

/// This copy of the browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Build {
    pub version: String,
    /// The release channel it follows (`updates::CHANNEL_NAME`).
    pub channel: String,
    /// The git commit it was built from; `None` when it was built outside a checkout.
    pub commit: Option<String>,
    /// CEF's version, which names Chromium's.
    pub cef: String,
    pub patches: Patches,
    /// How it was installed; `None`: not known yet.
    pub install: Option<InstallKind>,
}

/// Which of the project's libcef patches the running libcef has (`system::contents`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Patches {
    pub discard_in_place: bool,
    pub blocked_popups: bool,
    pub keyboard_lock_refused: bool,
    pub webauthn_card: bool,
}

/// This run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Run {
    pub safe_mode: bool,
    /// Failed starts in a row that made this run start in safe mode.
    pub crash_loop: Option<usize>,
    /// The last run did not close properly.
    pub unclean_exit: bool,
}

/// What the browser's features need of the system.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct System {
    /// The kernel's release (`/proc/sys/kernel/osrelease`), cleaned.
    pub kernel: Option<String>,
    /// The distribution's name ([`distribution`]).
    pub distribution: Option<String>,
    pub display: Display,
    /// GPU vendors ([`gpu_vendor`]), sorted, without repeats.
    pub gpus: Vec<String>,
    /// cgroup v2 is mounted; `None`: unknown.
    pub cgroup_v2: Option<bool>,
    pub scope: Scope,
    pub swap: Option<Swap>,
    /// zswap is on; `None`: unknown (no zswap in this kernel).
    pub zswap: Option<bool>,
    pub sandbox: Sandbox,
    /// A TPM 2.0 resource manager device (`/dev/tpmrm0`) exists.
    pub tpm: bool,
    /// libfido2, which security keys are used through, can be loaded.
    pub fido2: bool,
}

/// The desktop session as the environment describes it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Display {
    /// `XDG_SESSION_TYPE`, cleaned.
    pub session_type: Option<String>,
    /// `WAYLAND_DISPLAY` and `DISPLAY` are set (their values are not kept).
    pub wayland: bool,
    pub x11: bool,
    /// `XDG_CURRENT_DESKTOP`, cleaned.
    pub desktop: Option<String>,
    /// A compositor known by a variable of its own ([`compositor`]).
    pub compositor: Option<&'static str>,
}

/// The browser's own systemd scope (`system::scope`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// The browser runs in its scope, one cgroup per renderer.
    Own,
    /// It had one, and another program moved the browser out.
    Left,
    /// It has none (no systemd user session, or it could not be created).
    None,
}

/// Swap devices by kind, from `/proc/swaps` ([`swaps`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Swap {
    pub zram: usize,
    pub other: usize,
}

/// What Chromium's sandbox can start with. The browser never runs without it, so the
/// report says how, not whether.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sandbox {
    /// A root-owned, set-user-ID `chrome-sandbox` is beside the executable.
    pub setuid_helper: bool,
    /// Whether the kernel's settings allow unprivileged user namespaces, or why not
    /// (`updates::install::NoSandbox::reason`).
    pub user_namespaces: Result<(), &'static str>,
}

/// The plugins with logic and the installed ones.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Plugins {
    pub installed: usize,
    pub unpacked: usize,
    /// Of both, those whose host reports a failure.
    pub failed: usize,
    /// Each plugin's id (cleaned), whether it is installed and its state, only when
    /// the user asked for them.
    pub ids: Option<Vec<(String, bool, String)>>,
}

/// `text` without control characters, trimmed and cut to [`MAX_NAME`] characters;
/// `None` when nothing is left.
pub fn clean(text: &str) -> Option<String> {
    let kept: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let kept: String = kept.trim().chars().take(MAX_NAME).collect();
    let kept = kept.trim_end().to_string();
    (!kept.is_empty()).then_some(kept)
}

/// The distribution's name from the text of `os-release`: `PRETTY_NAME`, else `NAME`
/// and `VERSION_ID`, unquoted and cleaned. The last assignment of a key wins, as in the
/// shell the file is written for.
pub fn distribution(os_release: &str) -> Option<String> {
    let value = |key: &str| {
        os_release
            .lines()
            .filter_map(|line| line.trim().strip_prefix(key)?.strip_prefix('='))
            .next_back()
            .map(|v| {
                let v = v.trim();
                v.strip_prefix('"')
                    .and_then(|v| v.strip_suffix('"'))
                    .or_else(|| v.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
                    .unwrap_or(v)
                    .to_string()
            })
            .and_then(|v| clean(&v))
    };
    value("PRETTY_NAME").or_else(|| match (value("NAME"), value("VERSION_ID")) {
        (Some(name), Some(version)) => clean(&format!("{name} {version}")),
        (name, _) => name,
    })
}

/// The vendor of a GPU from its PCI vendor id as `/sys/class/drm/card*/device/vendor`
/// holds it (`0x1002`); `None` when it is not a hexadecimal id.
pub fn gpu_vendor(text: &str) -> Option<String> {
    let id = u16::from_str_radix(text.trim().strip_prefix("0x")?, 16).ok()?;
    Some(match id {
        0x1002 => "AMD".to_string(),
        0x10de => "NVIDIA".to_string(),
        0x8086 => "Intel".to_string(),
        0x1af4 => "virtio".to_string(),
        0x15ad => "VMware".to_string(),
        0x1234 => "QEMU".to_string(),
        other => format!("PCI vendor {other:#06x}"),
    })
}

/// Swap devices by kind from the text of `/proc/swaps`: zram devices and the rest. The
/// names, which may be files in the user's home, are not kept.
pub fn swaps(text: &str) -> Swap {
    let mut swap = Swap::default();
    // The first line names the columns.
    for line in text.lines().skip(1) {
        match line.split_whitespace().next() {
            Some(name) if name.starts_with("/dev/zram") => swap.zram += 1,
            Some(_) => swap.other += 1,
            None => {}
        }
    }
    swap
}

/// The compositor, when one is known by a variable it sets for its clients (the
/// value, which may be a path, is not read).
pub fn compositor(is_set: impl Fn(&str) -> bool) -> Option<&'static str> {
    const KNOWN: [(&str, &str); 3] = [
        ("HYPRLAND_INSTANCE_SIGNATURE", "Hyprland"),
        ("SWAYSOCK", "Sway"),
        ("NIRI_SOCKET", "niri"),
    ];
    KNOWN
        .iter()
        .find(|(variable, _)| is_set(variable))
        .map(|(_, name)| *name)
}

fn yes_no(on: bool) -> &'static str {
    if on { "yes" } else { "no" }
}

fn known_yes_no(value: Option<bool>) -> &'static str {
    value.map_or("unknown", yes_no)
}

fn or_unknown(value: Option<&str>) -> &str {
    value.unwrap_or("unknown")
}

fn install_name(kind: InstallKind) -> &'static str {
    match kind {
        InstallKind::System => "system package",
        InstallKind::AppImage => "AppImage",
        InstallKind::Developer => "developer build",
        InstallKind::Other => "other (copied by hand)",
    }
}

/// The report as plain text, one fact per line.
pub fn report(facts: &Facts) -> String {
    let mut out = String::new();
    let mut line = |label: &str, value: &str| {
        out.push_str(label);
        out.push_str(": ");
        out.push_str(value);
        out.push('\n');
    };
    let b = &facts.build;
    line("Browser", &b.version);
    line("Channel", &b.channel);
    line(
        "Commit",
        b.commit.as_deref().unwrap_or("not recorded in this build"),
    );
    line("CEF", &b.cef);
    line(
        "libcef patches",
        &format!(
            "discard in place {}, blocked pop-up notice {}, keyboard lock refused {}, WebAuthn card {}",
            yes_no(b.patches.discard_in_place),
            yes_no(b.patches.blocked_popups),
            yes_no(b.patches.keyboard_lock_refused),
            yes_no(b.patches.webauthn_card)
        ),
    );
    line("Installed as", b.install.map_or("unknown", install_name));
    let r = &facts.run;
    let safe_mode = match (r.safe_mode, r.crash_loop) {
        (_, Some(n)) => format!("yes, after {n} failed starts in a row"),
        (true, None) => "yes, asked for with --safe-mode".to_string(),
        (false, None) => "no".to_string(),
    };
    line("Safe mode", &safe_mode);
    line("Last run closed properly", yes_no(!r.unclean_exit));
    match &facts.system {
        Ok(s) => {
            line("Kernel", or_unknown(s.kernel.as_deref()));
            line("Distribution", or_unknown(s.distribution.as_deref()));
            let d = &s.display;
            line(
                "Session",
                &format!(
                    "{}; WAYLAND_DISPLAY {}, DISPLAY {}",
                    or_unknown(d.session_type.as_deref()),
                    if d.wayland { "set" } else { "unset" },
                    if d.x11 { "set" } else { "unset" }
                ),
            );
            line("Desktop", or_unknown(d.desktop.as_deref()));
            line("Compositor", or_unknown(d.compositor));
            let gpus = s.gpus.join(", ");
            line("GPU", if gpus.is_empty() { "unknown" } else { &gpus });
            line("cgroup v2", known_yes_no(s.cgroup_v2));
            line(
                "Own systemd scope",
                match s.scope {
                    Scope::Own => "yes",
                    Scope::Left => "no, another program moved the browser out of it",
                    Scope::None => "no",
                },
            );
            let swap = match s.swap {
                Some(w) => format!("zram {}, other {}", w.zram, w.other),
                None => "unknown".to_string(),
            };
            line("Swap devices", &swap);
            line("zswap", known_yes_no(s.zswap));
            line(
                "Sandbox",
                &format!(
                    "on; setuid helper {}; user namespaces {}",
                    yes_no(s.sandbox.setuid_helper),
                    match s.sandbox.user_namespaces {
                        Ok(()) => "allowed by the kernel's settings",
                        Err(why) => why,
                    }
                ),
            );
            line("TPM 2.0 device", yes_no(s.tpm));
            line("libfido2", yes_no(s.fido2));
        }
        Err(why) => line("System", why),
    }
    let p = &facts.plugins;
    line(
        "Plugins",
        &format!(
            "{} installed, {} unpacked, {} failed",
            p.installed, p.unpacked, p.failed
        ),
    );
    match &p.ids {
        None => line("Plugin ids", "not included"),
        Some(ids) if ids.is_empty() => line("Plugin ids", "none"),
        Some(ids) => {
            let list: Vec<String> = ids
                .iter()
                .map(|(id, installed, state)| {
                    let kind = if *installed { "installed" } else { "unpacked" };
                    format!("{id} ({kind}, {state})")
                })
                .collect();
            line("Plugin ids", &list.join("; "));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Facts {
        Facts {
            build: Build {
                version: "0.0.1".into(),
                channel: "beta".into(),
                commit: Some("0123456789ab".into()),
                cef: "158.0.6+g23f1736+chromium-158.0.8127.89".into(),
                patches: Patches {
                    discard_in_place: true,
                    blocked_popups: true,
                    keyboard_lock_refused: false,
                    webauthn_card: true,
                },
                install: Some(InstallKind::AppImage),
            },
            run: Run {
                safe_mode: true,
                crash_loop: Some(3),
                unclean_exit: true,
            },
            system: Ok(System {
                kernel: Some("6.12.1-arch1-1".into()),
                distribution: Some("Arch Linux".into()),
                display: Display {
                    session_type: Some("wayland".into()),
                    wayland: true,
                    x11: true,
                    desktop: Some("Hyprland".into()),
                    compositor: Some("Hyprland"),
                },
                gpus: vec!["AMD".into(), "Intel".into()],
                cgroup_v2: Some(true),
                scope: Scope::Left,
                swap: Some(Swap { zram: 1, other: 1 }),
                zswap: None,
                sandbox: Sandbox {
                    setuid_helper: false,
                    user_namespaces: Err(
                        "this system's AppArmor settings allow the sandbox only to installed programs",
                    ),
                },
                tpm: true,
                fido2: false,
            }),
            plugins: Plugins {
                installed: 2,
                unpacked: 1,
                failed: 1,
                ids: None,
            },
        }
    }

    #[test]
    fn the_report_says_each_fact_on_its_own_line() {
        let expected = "\
Browser: 0.0.1
Channel: beta
Commit: 0123456789ab
CEF: 158.0.6+g23f1736+chromium-158.0.8127.89
libcef patches: discard in place yes, blocked pop-up notice yes, keyboard lock refused no, WebAuthn card yes
Installed as: AppImage
Safe mode: yes, after 3 failed starts in a row
Last run closed properly: no
Kernel: 6.12.1-arch1-1
Distribution: Arch Linux
Session: wayland; WAYLAND_DISPLAY set, DISPLAY set
Desktop: Hyprland
Compositor: Hyprland
GPU: AMD, Intel
cgroup v2: yes
Own systemd scope: no, another program moved the browser out of it
Swap devices: zram 1, other 1
zswap: unknown
Sandbox: on; setuid helper no; user namespaces this system's AppArmor settings allow the sandbox only to installed programs
TPM 2.0 device: yes
libfido2: no
Plugins: 2 installed, 1 unpacked, 1 failed
Plugin ids: not included
";
        assert_eq!(report(&facts()), expected);
    }

    #[test]
    fn plugin_ids_are_listed_only_when_asked_for() {
        let mut f = facts();
        assert!(!report(&f).contains("org.example"));
        f.plugins.ids = Some(vec![
            ("org.example.a".into(), true, "running".into()),
            ("org.example.b".into(), false, "failed".into()),
        ]);
        assert!(report(&f).ends_with(
            "Plugin ids: org.example.a (installed, running); org.example.b (unpacked, failed)\n"
        ));
        f.plugins.ids = Some(Vec::new());
        assert!(report(&f).ends_with("Plugin ids: none\n"));
    }

    #[test]
    fn a_clean_run_without_system_facts_says_so() {
        let mut f = facts();
        f.build.commit = None;
        f.run = Run {
            safe_mode: false,
            crash_loop: None,
            unclean_exit: false,
        };
        f.system = Err("not collected on windows".into());
        let text = report(&f);
        assert!(text.contains("Commit: not recorded in this build\n"));
        assert!(text.contains("Safe mode: no\nLast run closed properly: yes\n"));
        assert!(text.contains("System: not collected on windows\n"));
        assert!(!text.contains("Kernel"));
        f.run.safe_mode = true;
        assert!(report(&f).contains("Safe mode: yes, asked for with --safe-mode\n"));
    }

    #[test]
    fn names_lose_control_characters_and_are_cut() {
        assert_eq!(clean("  Arch\nLinux\t "), Some("Arch Linux".into()));
        assert_eq!(clean("\u{1b}[31m"), Some("[31m".into()));
        assert_eq!(clean(" \n\t"), None);
        let long = "x".repeat(MAX_NAME + 20);
        assert_eq!(clean(&long).unwrap().chars().count(), MAX_NAME);
        assert_eq!(
            clean(&"é".repeat(MAX_NAME + 1)).unwrap().chars().count(),
            MAX_NAME
        );
    }

    #[test]
    fn the_distribution_is_its_pretty_name_or_its_name_and_version() {
        let text = "NAME=\"Fedora Linux\"\nVERSION_ID=41\nPRETTY_NAME=\"Fedora Linux 41 (Workstation Edition)\"\n";
        assert_eq!(
            distribution(text).as_deref(),
            Some("Fedora Linux 41 (Workstation Edition)")
        );
        assert_eq!(
            distribution("NAME='Debian GNU/Linux'\nVERSION_ID=\"13\"\n").as_deref(),
            Some("Debian GNU/Linux 13")
        );
        assert_eq!(distribution("NAME=Arch\n").as_deref(), Some("Arch"));
        // The last assignment wins; a key that only starts like another is not it.
        assert_eq!(
            distribution("PRETTY_NAME=old\nPRETTY_NAME_X=no\nPRETTY_NAME=\"new\"\n").as_deref(),
            Some("new")
        );
        assert_eq!(distribution("PRETTY_NAME=\"\x07\"\n"), None);
        assert_eq!(distribution(""), None);
    }

    #[test]
    fn gpu_vendors_are_named_from_their_pci_ids() {
        assert_eq!(gpu_vendor("0x1002\n").as_deref(), Some("AMD"));
        assert_eq!(gpu_vendor("0x10de").as_deref(), Some("NVIDIA"));
        assert_eq!(gpu_vendor("0x8086").as_deref(), Some("Intel"));
        assert_eq!(gpu_vendor("0xabcd").as_deref(), Some("PCI vendor 0xabcd"));
        for bad in ["", "1002", "0x", "0x12345", "0xzz", "AMD"] {
            assert_eq!(gpu_vendor(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn swap_devices_are_counted_by_kind_without_their_names() {
        let text = "Filename\t\t\t\tType\t\tSize\t\tUsed\t\tPriority\n\
/dev/zram0                              partition\t8388604\t\t0\t\t100\n\
/home/someone/swapfile                  file\t\t4194300\t\t0\t\t-2\n\
/dev/nvme0n1p3                          partition\t16777212\t0\t\t-3\n";
        assert_eq!(swaps(text), Swap { zram: 1, other: 2 });
        assert_eq!(swaps("Filename Type Size Used Priority\n"), Swap::default());
        assert_eq!(swaps(""), Swap::default());
    }

    #[test]
    fn a_compositor_is_known_only_by_its_own_variable() {
        assert_eq!(
            compositor(|v| v == "HYPRLAND_INSTANCE_SIGNATURE"),
            Some("Hyprland")
        );
        assert_eq!(compositor(|v| v == "SWAYSOCK"), Some("Sway"));
        assert_eq!(compositor(|v| v == "WAYLAND_DISPLAY"), None);
    }
}
