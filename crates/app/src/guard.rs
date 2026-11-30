//! Startup hardening for the browser process.
//!
//! Infostealers and targeted malware abuse Chromium command-line switches to
//! open a debugging channel, load an extension or weaken isolation on the
//! user's real profile. Like Chrome 136+, we only accept those switches when
//! the browser runs on a throwaway profile (`--user-data-dir` pointing
//! somewhere other than the real profile), which holds no user secrets.

use std::path::{Path, PathBuf};

/// Switches that are refused on the real profile.
///
/// Matching is exact on the switch name (without leading dashes).
const DANGEROUS_SWITCHES: &[&str] = &[
    // Debugging channels (cookie theft via CDP).
    "remote-debugging-port",
    "remote-debugging-pipe",
    "remote-debugging-address",
    "remote-allow-origins",
    // Code loading.
    "load-extension",
    "disable-extensions-except",
    "renderer-cmd-prefix",
    "utility-cmd-prefix",
    "gpu-launcher",
    "js-flags",
    // Isolation weakening.
    "disable-web-security",
    "disable-site-isolation-trials",
    "disable-features",
    "enable-features",
    // TLS weakening.
    "ignore-certificate-errors",
    "ignore-certificate-errors-spki-list",
    "allow-running-insecure-content",
    // Activity reporting: prints tab, workspace and window events to stderr, which a
    // program that launches the browser could read.
    "log-events",
];

/// Switches that disable the sandbox. Refused on every profile, throwaway or not:
/// running web content unsandboxed is never an acceptable debugging shortcut.
const SANDBOX_SWITCHES: &[&str] = &["no-sandbox", "single-process"];

/// Environment variables that let another process inject code at load time.
const INJECTION_ENV_VARS: &[&str] = &["LD_PRELOAD", "LD_AUDIT"];

/// A command-line switch as parsed from `argv`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Switch {
    pub name: String,
    pub value: Option<String>,
}

/// Why the browser refused to start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub switches: Vec<String>,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "refusing to start: the switch(es) --{} are not allowed on the real profile. \
             Use a throwaway profile with --user-data-dir=<empty directory> for debugging.",
            self.switches.join(", --")
        )
    }
}

/// Switch prefixes Chromium accepts, longest first (`kSwitchPrefixes` in
/// `base/command_line.cc`).
const SWITCH_PREFIXES: &[&str] = &["--", "-"];
/// On Windows Chromium also accepts `/`, so `/remote-debugging-port=9222` is a switch.
const WINDOWS_SWITCH_PREFIXES: &[&str] = &["--", "-", "/"];

/// Parses Chromium-style switches (`--name`, `--name=value`, `-name`, and on Windows
/// `/name`). Names are lowercased, as Chromium does on Windows.
///
/// Parsing stops at a bare `--`, after which everything is positional, matching
/// Chromium's `base::CommandLine`.
pub fn parse_switches<I, S>(args: I) -> Vec<Switch>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    parse_switches_for(args, cfg!(windows))
}

/// [`parse_switches`] with or without the Windows prefixes, so that both are tested on
/// every platform.
fn parse_switches_for<I, S>(args: I, windows: bool) -> Vec<Switch>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let prefixes = if windows {
        WINDOWS_SWITCH_PREFIXES
    } else {
        SWITCH_PREFIXES
    };
    let mut switches = Vec::new();
    for arg in args {
        let arg = arg.as_ref();
        if arg == "--" {
            break;
        }
        let Some(body) = prefixes.iter().find_map(|p| arg.strip_prefix(p)) else {
            continue;
        };
        if body.is_empty() {
            continue;
        }
        let (name, value) = match body.split_once('=') {
            Some((name, value)) => (name, Some(value.to_string())),
            None => (body, None),
        };
        switches.push(Switch {
            name: name.to_ascii_lowercase(),
            value,
        });
    }
    switches
}

/// Returns `true` when this invocation is a CEF/Chromium subprocess.
pub fn is_subprocess(switches: &[Switch]) -> bool {
    switches.iter().any(|s| s.name == "type")
}

/// The effective `--user-data-dir` (Chromium uses the last occurrence).
pub fn user_data_dir(switches: &[Switch]) -> Option<PathBuf> {
    switches
        .iter()
        .rev()
        .find(|s| s.name == "user-data-dir")
        .and_then(|s| s.value.as_deref())
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Checks the browser-process switches against the real profile location.
pub fn check_switches(switches: &[Switch], real_profile_root: &Path) -> Result<(), Refusal> {
    check_switches_for(switches, real_profile_root, cfg!(windows))
}

/// Whether the browser runs on a throwaway profile: a `--user-data-dir` that is not
/// the real profile. Developer features (such as the page menu's "Inspect") are only
/// offered there.
pub fn is_throwaway(switches: &[Switch], real_profile_root: &Path) -> bool {
    throwaway_for(switches, real_profile_root, cfg!(windows))
}

fn throwaway_for(switches: &[Switch], real_profile_root: &Path, windows: bool) -> bool {
    user_data_dir(switches).is_some_and(|dir| !same_location(&dir, real_profile_root, windows))
}

/// [`check_switches`] with or without the Windows path rules.
fn check_switches_for(
    switches: &[Switch],
    real_profile_root: &Path,
    windows: bool,
) -> Result<(), Refusal> {
    let throwaway = throwaway_for(switches, real_profile_root, windows);

    let mut refused: Vec<String> = switches
        .iter()
        .filter(|s| {
            SANDBOX_SWITCHES.contains(&s.name.as_str())
                || (!throwaway && DANGEROUS_SWITCHES.contains(&s.name.as_str()))
        })
        .map(|s| s.name.clone())
        .collect();
    refused.sort();
    refused.dedup();

    if refused.is_empty() {
        Ok(())
    } else {
        Err(Refusal { switches: refused })
    }
}

/// Returns the names of code-injection environment variables that are set.
pub fn injection_env_vars(lookup: impl Fn(&str) -> Option<String>) -> Vec<&'static str> {
    INJECTION_ENV_VARS
        .iter()
        .copied()
        .filter(|name| lookup(name).is_some_and(|v| !v.is_empty()))
        .collect()
}

/// Whether `a` is `b` or inside it, resolving symlinks and `..` when both exist.
///
/// When they do not (the real profile before the first start), Windows paths are
/// compared the way Windows resolves them: without regard to case, with `/` and `\`
/// alike, `.` and `..` applied, and trailing dots and spaces of each component dropped
/// (`northlight-browser.` opens `northlight-browser`).
fn same_location(a: &Path, b: &Path, windows: bool) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b || a.starts_with(&b),
        _ if windows => {
            let (a, b) = (
                windows_components(&a.to_string_lossy()),
                windows_components(&b.to_string_lossy()),
            );
            a.starts_with(&b)
        }
        _ => a == b || a.starts_with(b),
    }
}

/// The components of a Windows path as Windows resolves them (see [`same_location`]).
/// `..` never climbs above the first component (the drive), as `C:\..` is `C:\`.
fn windows_components(path: &str) -> Vec<String> {
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    let mut parts: Vec<String> = Vec::new();
    for raw in path.split(['\\', '/']) {
        if raw == ".." {
            if parts.len() > 1 {
                parts.pop();
            }
            continue;
        }
        // "", "." and runs of dots or spaces name the current directory.
        let part = raw.trim_end_matches(['.', ' ']);
        if !part.is_empty() {
            parts.push(part.to_lowercase());
        }
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn real_root() -> PathBuf {
        PathBuf::from("/nonexistent/home/user/.local/share/northlight-browser")
    }

    #[test]
    fn parses_long_short_and_valued_switches() {
        let parsed = parse_switches([
            "browser",
            "--No-Sandbox",
            "-type=renderer",
            "--url=x=y",
            "https://a.b",
        ]);
        assert_eq!(
            parsed,
            vec![
                Switch {
                    name: "no-sandbox".into(),
                    value: None
                },
                Switch {
                    name: "type".into(),
                    value: Some("renderer".into())
                },
                Switch {
                    name: "url".into(),
                    value: Some("x=y".into())
                },
            ]
        );
    }

    #[test]
    fn stops_parsing_at_double_dash() {
        let parsed = parse_switches(["browser", "--", "--remote-debugging-port=9222"]);
        assert!(parsed.is_empty());
    }

    #[test]
    fn refuses_every_dangerous_switch_on_real_profile() {
        for name in DANGEROUS_SWITCHES {
            let switches = parse_switches([format!("--{name}=1")]);
            let result = check_switches(&switches, &real_root());
            assert_eq!(
                result,
                Err(Refusal {
                    switches: vec![(*name).to_string()]
                }),
                "switch --{name} must be refused"
            );
        }
    }

    #[test]
    fn refuses_sandbox_switches_on_every_profile() {
        for name in SANDBOX_SWITCHES {
            for profile in ["", "--user-data-dir=/tmp/throwaway"] {
                let switches = parse_switches([profile.to_string(), format!("--{name}")]);
                assert_eq!(
                    check_switches(&switches, &real_root()),
                    Err(Refusal {
                        switches: vec![(*name).to_string()]
                    }),
                    "--{name} must be refused with profile {profile:?}"
                );
            }
        }
    }

    #[test]
    fn repeated_switches_are_reported_once() {
        let switches = parse_switches(["--no-sandbox", "--js-flags=x", "--no-sandbox"]);
        assert_eq!(
            check_switches(&switches, &real_root()),
            Err(Refusal {
                switches: vec!["js-flags".into(), "no-sandbox".into()]
            })
        );
    }

    #[test]
    fn allows_dangerous_switches_on_throwaway_profile() {
        let switches = parse_switches([
            "--user-data-dir=/tmp/throwaway",
            "--remote-debugging-port=9222",
        ]);
        assert_eq!(check_switches(&switches, &real_root()), Ok(()));
    }

    #[test]
    fn only_another_user_data_dir_is_a_throwaway_profile() {
        let throwaway = |args: &[String]| is_throwaway(&parse_switches(args), &real_root());
        let real = real_root().display().to_string();
        assert!(throwaway(&["--user-data-dir=/tmp/throwaway".into()]));
        assert!(!throwaway(&[]));
        assert!(!throwaway(&[format!("--user-data-dir={real}")]));
        assert!(!throwaway(&[format!("--user-data-dir={real}/profile")]));
        // The last occurrence wins, as for the checks.
        assert!(!throwaway(&[
            "--user-data-dir=/tmp/throwaway".into(),
            format!("--user-data-dir={real}")
        ]));
    }

    #[test]
    fn user_data_dir_inside_real_profile_is_still_real() {
        let inside = real_root().join("profile");
        let switches = parse_switches([
            format!("--user-data-dir={}", inside.display()),
            "--load-extension=/tmp/evil".to_string(),
        ]);
        assert!(check_switches(&switches, &real_root()).is_err());
    }

    #[test]
    fn last_user_data_dir_wins() {
        let switches = parse_switches([
            "--user-data-dir=/tmp/throwaway".to_string(),
            format!("--user-data-dir={}", real_root().display()),
            "--no-sandbox".to_string(),
        ]);
        assert!(check_switches(&switches, &real_root()).is_err());
    }

    #[test]
    fn empty_user_data_dir_means_real_profile() {
        let switches = parse_switches(["--user-data-dir=", "--no-sandbox"]);
        assert_eq!(user_data_dir(&switches), None);
        assert!(check_switches(&switches, &real_root()).is_err());
    }

    #[test]
    fn harmless_switches_are_allowed() {
        let switches = parse_switches(["--url=https://example.org", "--ozone-platform=wayland"]);
        assert_eq!(check_switches(&switches, &real_root()), Ok(()));
    }

    fn windows_root() -> PathBuf {
        PathBuf::from(r"C:\Users\u\AppData\Local\northlight-browser")
    }

    #[test]
    fn windows_accepts_slash_prefixed_switches_in_any_case() {
        for name in DANGEROUS_SWITCHES {
            for arg in [
                format!("/{name}=1"),
                format!("/{}=1", name.to_uppercase()),
                format!("-{name}=1"),
                format!("--{}", name.to_uppercase()),
            ] {
                let switches = parse_switches_for([arg.as_str()], true);
                assert_eq!(
                    check_switches_for(&switches, &windows_root(), true),
                    Err(Refusal {
                        switches: vec![(*name).to_string()]
                    }),
                    "{arg} must be refused on Windows"
                );
            }
        }
        for name in SANDBOX_SWITCHES {
            let switches = parse_switches_for([format!("/{name}")], true);
            assert!(check_switches_for(&switches, &windows_root(), true).is_err());
        }
    }

    #[test]
    fn slash_is_not_a_prefix_outside_windows() {
        assert!(parse_switches_for(["/remote-debugging-port=9222"], false).is_empty());
        assert!(parse_switches_for(["--", "/no-sandbox"], true).is_empty());
    }

    #[test]
    fn windows_spellings_of_the_real_profile_are_the_real_profile() {
        for dir in [
            r"C:\Users\u\AppData\Local\northlight-browser",
            r"c:\users\U\appdata\local\NORTHLIGHT-BROWSER",
            "C:/Users/u/AppData/Local/northlight-browser",
            r"C:\Users\u\AppData\Local\northlight-browser\",
            r"C:\Users\u\AppData\Local\northlight-browser. .",
            r"C:\Users\u\AppData\Local\.\northlight-browser",
            r"C:\Users\u\AppData\Local\x\..\northlight-browser",
            r"C:\..\Users\u\AppData\Local\northlight-browser",
            r"C:\\Users\\u\AppData\Local\northlight-browser",
            r"\\?\C:\Users\u\AppData\Local\northlight-browser",
            r"C:\Users\u\AppData\Local\northlight-browser\profile",
        ] {
            let switches = parse_switches_for(
                [
                    format!("--user-data-dir={dir}"),
                    "/remote-debugging-port=1".into(),
                ],
                true,
            );
            assert!(
                check_switches_for(&switches, &windows_root(), true).is_err(),
                "{dir} must count as the real profile"
            );
        }
    }

    #[test]
    fn windows_other_directories_are_throwaway() {
        for dir in [
            r"C:\Users\u\AppData\Local\northlight-browser-dev",
            r"C:\Users\u\AppData\Local\Temp\northlight-browser",
            r"D:\Users\u\AppData\Local\northlight-browser",
        ] {
            let switches = parse_switches_for(
                [
                    format!("--user-data-dir={dir}"),
                    "/remote-debugging-port=1".into(),
                ],
                true,
            );
            assert_eq!(
                check_switches_for(&switches, &windows_root(), true),
                Ok(()),
                "{dir}"
            );
        }
    }

    #[test]
    fn detects_injection_env_vars() {
        let found = injection_env_vars(|name| match name {
            "LD_PRELOAD" => Some("/tmp/evil.so".into()),
            "LD_AUDIT" => Some(String::new()),
            _ => None,
        });
        assert_eq!(found, vec!["LD_PRELOAD"]);
    }

    #[test]
    fn detects_subprocess() {
        assert!(is_subprocess(&parse_switches(["--type=gpu-process"])));
        assert!(!is_subprocess(&parse_switches(["--url=https://a.b"])));
    }
}
