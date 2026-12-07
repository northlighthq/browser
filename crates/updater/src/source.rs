//! Where releases come from: the release root key, the manifest's address and the
//! release files' address compiled in, which nothing the user runs can change.
//!
//! A build where the key or the manifest's address is `None` refuses every install and
//! update (ADR 0056). The manifest's address names the release channel the updater was
//! built for (`NYZURI_CHANNEL`, ADR 0077), and manifests of another channel are refused. The manifest is fetched
//! from its own host without redirects; the release files come from another host,
//! which redirects (ADR 0068). Builds with the `test-source` feature, made only for the
//! packaging tests in containers, read all three instead from `/etc/<name>/test-source`,
//! a file that must belong to root and be writable by root alone, and say so on every
//! run; release builds do not contain that code.

use package::key::PublicKey;
use package::releases::{Arch, Channel};
use package::version::Version;

/// The project's offline release root key (64 hex digits), the same as the browser's
/// (`updates::RELEASE_ROOT_KEY`); `None` refuses every install and update.
pub const RELEASE_ROOT_KEY: Option<&str> =
    Some("ea5209265885e32febbe807d800e8ee4864e3e93fffd2d2caa8cf7bdf8e197cf");

/// The release channel this updater follows, chosen when it is built (ADR 0077):
/// `NYZURI_CHANNEL`, `stable` when unset, `beta` or `nightly`; `build.rs` refuses any
/// other value. The same as the browser's (`updates::CHANNEL_NAME`) when both are built
/// together.
pub const CHANNEL_NAME: &str = env!("NYZURI_BUILD_CHANNEL");

/// Where this architecture's release manifest for this build's channel is (HTTPS; its
/// signature at the same address with `.sig` added); `None` refuses every install and
/// update. The same as the browser's (`updates::RELEASE_MANIFEST_URL`). Written out
/// whole so that the release script can find it in the executable.
pub const RELEASE_MANIFEST_URL: Option<&str> = Some(concat!(
    "https://updates.uqlock.com/",
    env!("NYZURI_BUILD_CHANNEL"),
    "/x86_64/manifest.json"
));

/// The release channel this build follows ([`CHANNEL_NAME`]).
pub fn channel() -> Result<Channel, String> {
    Channel::from_name(CHANNEL_NAME)
        .ok_or_else(|| format!("this build's release channel {CHANNEL_NAME:?} is unknown"))
}

/// Where each release file is: `{version}` stands for the release's version and
/// `{file}` for the file's name, both as the signed manifest lists them. The project's
/// GitHub releases, tagged `v<version>`; GitHub redirects every download to its asset
/// host, so these downloads follow redirects ([`crate::net`]), the manifest's never.
pub const RELEASE_FILES_URL: &str =
    "https://github.com/uqlock/browser/releases/download/v{version}/{file}";

/// Where releases come from.
#[derive(Debug, Clone)]
pub struct Source {
    pub root: PublicKey,
    /// The manifest's address.
    pub url: String,
    /// The release files' address, with `{version}` and `{file}` ([`check_files`]).
    pub files: String,
    pub arch: Arch,
    /// The channel this updater follows ([`CHANNEL_NAME`]): manifests of another are
    /// refused.
    pub channel: Channel,
    /// Refuse anything but HTTPS (always, except for a test source).
    pub https_only: bool,
}

impl Source {
    /// The address of the file `file` of release `version`, both from the signed
    /// manifest (whose parser allows only `[0-9A-Za-z.-]` in a version and
    /// `[0-9A-Za-z._+~-]` in a file name, so neither needs escaping in a URL path).
    pub fn file_url(&self, version: &Version, file: &str) -> String {
        self.files
            .replace("{version}", &version.to_string())
            .replace("{file}", file)
    }
}

/// Checks the release files' address: `https://` (or `http://` for a test source),
/// `{file}` once, `{version}` at most once, before `{file}`, and no other braces, so
/// that a file name can only fill the place meant for it.
pub fn check_files(files: &str, https_only: bool) -> Result<(), String> {
    let scheme_ok = files.starts_with("https://") || (!https_only && files.starts_with("http://"));
    if !scheme_ok {
        return Err(format!(
            "the release files' address {} is not HTTPS",
            crate::quoted(files)
        ));
    }
    let rest = files.replacen("{version}", "", 1).replacen("{file}", "", 1);
    let version_at = files.find("{version}");
    let file_at = files.find("{file}");
    let placed = match (version_at, file_at) {
        (_, None) => false,
        (Some(v), Some(f)) => v < f,
        (None, Some(_)) => true,
    };
    if !placed || rest.contains(['{', '}']) || files.chars().any(|c| c.is_control() || c == ' ') {
        return Err(format!(
            "the release files' address {} needs {{file}} once, {{version}} at most once \
             before it, and no other braces or spaces",
            crate::quoted(files)
        ));
    }
    Ok(())
}

/// This build's source of releases, or why there is none.
pub fn configured() -> Result<Source, String> {
    #[cfg(feature = "test-source")]
    {
        test_source(std::path::Path::new(&format!(
            "/etc/{}/test-source",
            crate::NAME
        )))
    }
    #[cfg(not(feature = "test-source"))]
    {
        from_config(RELEASE_ROOT_KEY, RELEASE_MANIFEST_URL, RELEASE_FILES_URL)
    }
}

/// The source the compiled-in values give.
pub fn from_config(key: Option<&str>, url: Option<&str>, files: &str) -> Result<Source, String> {
    let (Some(key), Some(url)) = (key, url) else {
        return Err(
            "this build has no release root key or manifest address: installing and \
             updating are off until the project publishes releases"
                .to_string(),
        );
    };
    let root =
        PublicKey::from_hex(key).map_err(|e| format!("the release root key is refused: {e}"))?;
    if !url.starts_with("https://") {
        return Err(format!("the manifest address {url} is not HTTPS"));
    }
    check_files(files, true)?;
    Ok(Source {
        root,
        url: url.to_string(),
        files: files.to_string(),
        arch: this_arch()?,
        channel: channel()?,
        https_only: true,
    })
}

fn this_arch() -> Result<Arch, String> {
    Arch::from_name(std::env::consts::ARCH).ok_or_else(|| {
        format!(
            "the project builds no release for {}",
            std::env::consts::ARCH
        )
    })
}

/// Parses a test source: `root = <hex>`, `url = <http or https URL>` (the manifest's)
/// and `files = <http or https address with {version} and {file}>` lines.
pub fn parse_test_source(text: &str) -> Result<Source, String> {
    let mut root = None;
    let mut url = None;
    let mut files = None;
    for line in text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        match line.split_once('=').map(|(k, v)| (k.trim(), v.trim())) {
            Some(("root", value)) if root.is_none() => root = Some(value.to_string()),
            Some(("url", value)) if url.is_none() => url = Some(value.to_string()),
            Some(("files", value)) if files.is_none() => files = Some(value.to_string()),
            _ => {
                return Err(format!(
                    "the test source has the line {}",
                    crate::quoted(line)
                ));
            }
        }
    }
    let (Some(root), Some(url), Some(files)) = (root, url, files) else {
        return Err("the test source needs a root, a url and a files line".to_string());
    };
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(format!(
            "the test source's url {} is not HTTP",
            crate::quoted(&url)
        ));
    }
    check_files(&files, false)?;
    Ok(Source {
        root: PublicKey::from_hex(&root).map_err(|e| format!("the test source's root key: {e}"))?,
        url,
        files,
        arch: this_arch()?,
        channel: channel()?,
        https_only: false,
    })
}

/// Reads the test source at `path`, which must be a regular file of root's that only
/// root can write.
#[cfg(feature = "test-source")]
fn test_source(path: &std::path::Path) -> Result<Source, String> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if !meta.file_type().is_file() || meta.uid() != 0 || meta.mode() & 0o022 != 0 {
        return Err(format!(
            "{} must be a regular file of root's that only root can write",
            path.display()
        ));
    }
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    eprintln!(
        "warning: this updater was built for tests and takes its release key and address \
         from {}",
        path.display()
    );
    parse_test_source(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";

    const FILES: &str = "https://files.example.org/download/v{version}/{file}";

    #[test]
    fn nothing_is_installed_until_a_key_and_an_address_exist() {
        let url = Some("https://example.org/r.json");
        assert!(from_config(None, None, FILES).is_err());
        assert!(from_config(Some(KEY), None, FILES).is_err());
        assert!(from_config(None, url, FILES).is_err());
        assert!(from_config(Some(KEY), Some("http://example.org/r.json"), FILES).is_err());
        assert!(from_config(Some("00"), url, FILES).is_err());
        let source = from_config(Some(KEY), url, FILES).unwrap();
        assert!(source.https_only);
        // A build installs only once both the key and the address are compiled in.
        #[cfg(not(feature = "test-source"))]
        assert_eq!(
            configured().is_ok(),
            RELEASE_ROOT_KEY.is_some() && RELEASE_MANIFEST_URL.is_some()
        );
    }

    #[test]
    fn each_channel_has_a_manifest_address_of_its_own_and_this_build_uses_its_channels() {
        // Written by hand from the release host's layout (ADR 0068, ADR 0077).
        for (channel, url) in [
            (
                Channel::Stable,
                "https://updates.uqlock.com/stable/x86_64/manifest.json",
            ),
            (
                Channel::Beta,
                "https://updates.uqlock.com/beta/x86_64/manifest.json",
            ),
            (
                Channel::Nightly,
                "https://updates.uqlock.com/nightly/x86_64/manifest.json",
            ),
        ] {
            // The compiled-in address is the one of the channel this build follows.
            if channel.name() == CHANNEL_NAME {
                assert_eq!(RELEASE_MANIFEST_URL, Some(url));
            } else {
                assert_ne!(RELEASE_MANIFEST_URL, Some(url));
            }
        }
        let channel = channel().unwrap();
        assert_eq!(channel.name(), CHANNEL_NAME);
        let source = from_config(Some(KEY), Some("https://example.org/r.json"), FILES).unwrap();
        assert_eq!(source.channel, channel);
    }

    #[test]
    fn release_files_come_from_the_compiled_in_address_not_next_to_the_manifest() {
        let url = Some("https://updates.example.org/stable/x86_64/manifest.json");
        let source = from_config(Some(KEY), url, FILES).unwrap();
        let version = Version::parse("0.1.0-alpha.1").unwrap();
        assert_eq!(
            source.file_url(&version, "b-0.1.0-alpha.1-x86_64.AppImage"),
            "https://files.example.org/download/v0.1.0-alpha.1/b-0.1.0-alpha.1-x86_64.AppImage"
        );
        // The address compiled into this build: the project's GitHub release tags.
        let source = from_config(Some(KEY), url, RELEASE_FILES_URL).unwrap();
        assert_eq!(
            source.file_url(&Version::parse("1.2.3").unwrap(), "b-1.2.3-x86_64.AppImage"),
            "https://github.com/uqlock/browser/releases/download/v1.2.3/b-1.2.3-x86_64.AppImage"
        );
    }

    #[test]
    fn a_release_files_address_must_be_https_with_one_place_for_the_file() {
        check_files(FILES, true).unwrap();
        check_files("https://example.org/{file}", true).unwrap();
        check_files("http://127.0.0.1:8000/v{version}/{file}", false).unwrap();
        for bad in [
            "http://example.org/v{version}/{file}",
            "ftp://example.org/{file}",
            "https://example.org/v{version}/",
            "https://example.org/{file}/{file}",
            "https://example.org/{version}/{version}/{file}",
            "https://example.org/{file}/{version}",
            "https://example.org/{name}/{file}",
            "https://example.org/{file}{",
            "https://example.org/a b/{file}",
            "https://example.org/a\n/{file}",
        ] {
            assert!(check_files(bad, true).is_err(), "{bad}");
        }
        assert!(check_files("http://127.0.0.1/{file}", true).is_err());
    }

    #[test]
    fn a_test_source_is_parsed_strictly() {
        let ok = parse_test_source(&format!(
            "# t\nroot = {KEY}\nurl = http://127.0.0.1:8/r.json\n\
             files = http://127.0.0.1:8/d/v{{version}}/{{file}}\n"
        ))
        .unwrap();
        assert!(!ok.https_only);
        assert_eq!(ok.files, "http://127.0.0.1:8/d/v{version}/{file}");
        let files = "files = http://a/{file}";
        for bad in [
            format!("root = {KEY}"),
            "url = http://127.0.0.1/r.json".to_string(),
            format!("root = {KEY}\nurl = http://a/r"),
            format!("root = {KEY}\nroot = {KEY}\nurl = http://a/r\n{files}"),
            format!("root = {KEY}\nurl = file:///etc/passwd\n{files}"),
            format!("root = {KEY}\nurl = http://a/r\n{files}\nproxy = x"),
            format!("root = {KEY}\nurl = http://a/r\n{files}\n{files}"),
            format!("root = {KEY}\nurl = http://a/r\nfiles = http://a/x"),
        ] {
            assert!(parse_test_source(&bad).is_err(), "{bad}");
        }
    }
}
