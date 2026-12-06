//! Where releases come from: the release root key and the manifest's address compiled
//! in, which nothing the user runs can change.
//!
//! Both are `None` until the maintainers make the key and host the manifest (ADR 0056);
//! until then every install and update is refused. Builds with the `test-source`
//! feature, made only for the packaging tests in containers, read them instead from
//! `/etc/<name>/test-source`, a file that must belong to root and be writable by root
//! alone, and say so on every run; release builds do not contain that code.

use package::key::PublicKey;
use package::releases::Arch;

/// The project's offline release root key (64 hex digits), the same as the browser's
/// (`updates::RELEASE_ROOT_KEY`); `None` until the maintainers make one.
pub const RELEASE_ROOT_KEY: Option<&str> = None;

/// Where this architecture's release manifest is (HTTPS; its signature at the same
/// address with `.sig` added, and each release file next to it); `None` until the
/// maintainers host one.
pub const RELEASE_MANIFEST_URL: Option<&str> = None;

/// Where releases come from.
#[derive(Debug, Clone)]
pub struct Source {
    pub root: PublicKey,
    pub url: String,
    pub arch: Arch,
    /// Refuse anything but HTTPS (always, except for a test source).
    pub https_only: bool,
}

impl Source {
    /// The address of a release file named in the manifest: next to the manifest.
    pub fn file_url(&self, file: &str) -> String {
        match self.url.rfind('/') {
            Some(at) => format!("{}/{file}", &self.url[..at]),
            None => file.to_string(),
        }
    }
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
        from_config(RELEASE_ROOT_KEY, RELEASE_MANIFEST_URL)
    }
}

/// The source the compiled-in values give.
pub fn from_config(key: Option<&str>, url: Option<&str>) -> Result<Source, String> {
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
    Ok(Source {
        root,
        url: url.to_string(),
        arch: this_arch()?,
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

/// Parses a test source: `root = <hex>` and `url = <http or https URL>` lines.
pub fn parse_test_source(text: &str) -> Result<Source, String> {
    let mut root = None;
    let mut url = None;
    for line in text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        match line.split_once('=').map(|(k, v)| (k.trim(), v.trim())) {
            Some(("root", value)) if root.is_none() => root = Some(value.to_string()),
            Some(("url", value)) if url.is_none() => url = Some(value.to_string()),
            _ => {
                return Err(format!(
                    "the test source has the line {}",
                    crate::quoted(line)
                ));
            }
        }
    }
    let (Some(root), Some(url)) = (root, url) else {
        return Err("the test source needs a root and a url line".to_string());
    };
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(format!(
            "the test source's url {} is not HTTP",
            crate::quoted(&url)
        ));
    }
    Ok(Source {
        root: PublicKey::from_hex(&root).map_err(|e| format!("the test source's root key: {e}"))?,
        url,
        arch: this_arch()?,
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

    #[test]
    fn nothing_is_installed_until_a_key_and_an_address_exist() {
        assert!(from_config(None, None).is_err());
        assert!(from_config(Some(KEY), None).is_err());
        assert!(from_config(None, Some("https://example.org/r.json")).is_err());
        assert!(from_config(Some(KEY), Some("http://example.org/r.json")).is_err());
        assert!(from_config(Some("00"), Some("https://example.org/r.json")).is_err());
        let source = from_config(Some(KEY), Some("https://example.org/x/releases.json")).unwrap();
        assert!(source.https_only);
        assert_eq!(
            source.file_url("a.AppImage"),
            "https://example.org/x/a.AppImage"
        );
        // This build has no key yet, so it installs nothing.
        #[cfg(not(feature = "test-source"))]
        assert!(configured().is_err());
    }

    #[test]
    fn a_test_source_is_parsed_strictly() {
        let ok = parse_test_source(&format!(
            "# t\nroot = {KEY}\nurl = http://127.0.0.1:8/r.json\n"
        ))
        .unwrap();
        assert!(!ok.https_only);
        for bad in [
            format!("root = {KEY}"),
            "url = http://127.0.0.1/r.json".to_string(),
            format!("root = {KEY}\nroot = {KEY}\nurl = http://a/r"),
            format!("root = {KEY}\nurl = file:///etc/passwd"),
            format!("root = {KEY}\nurl = http://a/r\nproxy = x"),
        ] {
            assert!(parse_test_source(&bad).is_err(), "{bad}");
        }
    }
}
