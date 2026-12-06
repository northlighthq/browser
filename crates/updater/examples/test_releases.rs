//! Signed test releases for the AppImage container tests (`packaging/test/appimage.sh`),
//! made with throwaway keys from fixed seeds: never the project's.
//!
//! ```text
//! test_releases <old.AppImage> <new.AppImage> <out-dir>
//! ```
//!
//! `old` and `new` are AppImages without a manifest (`packaging/appimage/build.sh`) of
//! release 0.0.1 and 0.0.2. Writes to `out-dir`:
//!
//! - `root.hex`: the throwaway root key, for the updater's test source;
//! - `old.AppImage`: `old` with its signed manifest embedded (what the first install
//!   reads);
//! - `srv/<case>/`: what a release host serves in each case, `releases.json`, its
//!   `.sig` and the new AppImage: `noop` (serial 8, lists only the old release),
//!   `tampered` (serial 9, the new AppImage changed after signing), `badsig` (serial 9
//!   with the signature of another manifest), `expired` (serial 9, expired a day ago),
//!   `lower` (serial 7, after `noop`'s 8 was accepted), `good` (serial 10).

use package::key::SigningKey;
use package::releases::{self, Arch, Artifact, Channel, Delegation, Kind, Manifest, Release};
use package::version::Version;
use std::path::Path;
use std::process::ExitCode;

const NAME: &str = "northlight-browser";

fn root() -> SigningKey {
    SigningKey::from_seed(&[0x51; 32])
}

fn release_key() -> SigningKey {
    SigningKey::from_seed(&[0x52; 32])
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    use sha2::Digest;
    sha2::Sha256::digest(bytes).into()
}

fn file_name(version: &str) -> String {
    format!("{NAME}-{version}-x86_64.AppImage")
}

fn version(text: &str) -> Result<Version, String> {
    Version::parse(text).map_err(|why| format!("{text}: {why}"))
}

fn release(v: &str, image: &[u8]) -> Result<Release, String> {
    Ok(Release {
        version: version(v)?,
        date: "2026-12-05".to_string(),
        notes: format!("https://example.org/releases/{v}"),
        minimum: version("0.0.1")?,
        artifacts: vec![Artifact {
            kind: Kind::AppImage,
            file: file_name(v),
            size: image.len() as u64,
            sha256: sha256(image),
        }],
    })
}

struct Times {
    now: i64,
    arch: Arch,
}

impl Times {
    fn manifest(
        &self,
        serial: u64,
        generated: i64,
        expires: i64,
        releases: Vec<Release>,
    ) -> Manifest {
        Manifest {
            serial,
            generated,
            expires,
            channel: Channel::Stable,
            arch: self.arch,
            delegation: Delegation::sign(
                &root(),
                release_key().public_key(),
                1,
                self.now + 300 * 86_400,
            ),
            releases,
        }
    }
}

fn embedded(image: &[u8], m: &Manifest) -> Result<Vec<u8>, String> {
    let bytes = m.to_json();
    let signature = releases::sign(&bytes, &release_key());
    let mut out = image.to_vec();
    out.extend(releases::embedded_trailer(&bytes, &signature).ok_or("the manifest is too large")?);
    Ok(out)
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(path, bytes).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

fn serve(
    out: &Path,
    case: &str,
    m: &Manifest,
    signature_of: Option<&Manifest>,
    file: &[u8],
) -> Result<(), String> {
    let dir = out.join("srv").join(case);
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let bytes = m.to_json();
    let signed = signature_of.map_or_else(|| bytes.clone(), Manifest::to_json);
    write(&dir.join("releases.json"), &bytes)?;
    write(
        &dir.join("releases.json.sig"),
        &releases::sign(&signed, &release_key()),
    )?;
    write(&dir.join(file_name("0.0.2")), file)
}

fn run(old: &str, new: &str, out: &str) -> Result<(), String> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| "the clock is before 1970")?
        .as_secs() as i64;
    let arch =
        Arch::from_name(std::env::consts::ARCH).ok_or("no releases for this architecture")?;
    let t = Times { now, arch };
    let old = std::fs::read(old).map_err(|e| format!("cannot read {old}: {e}"))?;
    let new = std::fs::read(new).map_err(|e| format!("cannot read {new}: {e}"))?;
    let out = Path::new(out);
    std::fs::create_dir_all(out).map_err(|e| format!("cannot create {}: {e}", out.display()))?;
    write(
        &out.join("root.hex"),
        root().public_key().to_hex().as_bytes(),
    )?;

    let first = t.manifest(
        1,
        now - 3600,
        now + 7 * 86_400,
        vec![release("0.0.1", &old)?],
    );
    write(&out.join("old.AppImage"), &embedded(&old, &first)?)?;

    let both = || -> Result<Vec<Release>, String> {
        Ok(vec![release("0.0.2", &new)?, release("0.0.1", &old)?])
    };
    let good = t.manifest(10, now - 600, now + 7 * 86_400, both()?);
    let published = embedded(&new, &good)?;
    let noop = t.manifest(
        8,
        now - 3600,
        now + 7 * 86_400,
        vec![release("0.0.1", &old)?],
    );
    serve(out, "noop", &noop, None, &published)?;
    let mut tampered = published.clone();
    tampered[new.len() / 2] ^= 0x01;
    let nine = t.manifest(9, now - 1800, now + 7 * 86_400, both()?);
    serve(out, "tampered", &nine, None, &tampered)?;
    serve(out, "badsig", &nine, Some(&noop), &published)?;
    let expired = t.manifest(9, now - 10 * 86_400, now - 86_400, both()?);
    serve(out, "expired", &expired, None, &published)?;
    let lower = t.manifest(7, now - 1200, now + 7 * 86_400, both()?);
    serve(out, "lower", &lower, None, &published)?;
    serve(out, "good", &good, None, &published)?;
    println!("wrote {}", out.display());
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [old, new, out] = args.as_slice() else {
        eprintln!("usage: test_releases <old.AppImage> <new.AppImage> <out-dir>");
        return ExitCode::from(2);
    };
    match run(old, new, out) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
