use std::path::Path;

use sha2::{Digest, Sha256};

use crate::manifest::{Artifact, Manifest, PROTOCOL};

pub const PUBLIC_KEY: &str = "7d779a9ce42effe5b177ff2052ea400913ca1de4472e3831cf1a4404975e176c";

pub const FEED: &str = "https://github.com/znxr/EditAR/releases/latest/download/editar.json";

const KEY_ENV: &str = "EDITAR_UPDATE_KEY";
const FEED_LIMIT: usize = 256 * 1024;
const FEED_ENV: &str = "EDITAR_UPDATE_URL";
const LOCAL: &str = "http://127.0.0.1:";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub artifact: Artifact,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Check {
    UpToDate,
    Available(Release),
    Unsupported,
}

fn env_value(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn local_feed() -> Option<String> {
    env_value(FEED_ENV).filter(|url| url.starts_with(LOCAL))
}

pub fn public_key() -> String {
    local_feed()
        .and_then(|_| env_value(KEY_ENV))
        .unwrap_or_else(|| PUBLIC_KEY.to_string())
}

pub fn artifact_key() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("editar-linux-x64"),
        ("windows", "x86_64") => Some("editar-windows-x64"),
        ("macos", "aarch64") => Some("editar-macos-arm64"),
        _ => None,
    }
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (
        semver::Version::parse(candidate),
        semver::Version::parse(current),
    ) {
        (Ok(candidate), Ok(current)) => candidate > current,
        _ => false,
    }
}

pub fn evaluate(
    manifest: &Manifest,
    public_key: &str,
    current: &str,
    kind: Option<&str>,
) -> Result<Check, String> {
    manifest.verify(public_key)?;
    if manifest.protocol != PROTOCOL {
        return Err(format!(
            "the update feed speaks protocol {}, this build speaks {PROTOCOL}",
            manifest.protocol
        ));
    }
    let Some(kind) = kind else {
        return Ok(Check::Unsupported);
    };
    if !is_newer(&manifest.version, current) {
        return Ok(Check::UpToDate);
    }
    Ok(match manifest.artifacts.get(kind) {
        Some(artifact) => Check::Available(Release {
            version: manifest.version.clone(),
            artifact: artifact.clone(),
        }),
        None => Check::UpToDate,
    })
}

pub fn check(
    fetch: impl Fn(&str) -> Result<Vec<u8>, String>,
    current: &str,
) -> Result<Check, String> {
    let url = local_feed().unwrap_or_else(|| FEED.to_string());
    let body = fetch(&url)?;
    if body.len() > FEED_LIMIT {
        return Err(String::from("the list of versions is too large"));
    }
    let manifest = serde_json::from_slice(&body)
        .map_err(|error| format!("the list of versions can't be read: {error}"))?;
    evaluate(&manifest, &public_key(), current, artifact_key())
}

pub fn verify(file: &Path, artifact: &Artifact) -> Result<(), String> {
    let fail = |error: std::io::Error| format!("{}: {error}", file.display());
    let mut reader = std::fs::File::open(file).map_err(fail)?;
    let mut hasher = Sha256::new();
    let size = std::io::copy(&mut reader, &mut hasher).map_err(fail)?;
    if size != artifact.size {
        return Err(String::from("the download is not complete"));
    }
    if !hex::encode(hasher.finalize()).eq_ignore_ascii_case(artifact.sha256.trim()) {
        return Err(String::from("the download is damaged, so it was discarded"));
    }
    Ok(())
}

pub fn allowed(url: &str) -> bool {
    url.starts_with("https://") || local_feed().is_some() && url.starts_with(LOCAL)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::manifest;

    const SEED: [u8; 32] = [3; 32];

    fn signed(version: &str, protocol: u32) -> Manifest {
        let mut artifacts = BTreeMap::new();
        artifacts.insert(
            String::from("editar-linux-x64"),
            Artifact {
                url: String::from("https://example.test/EditAR.AppImage"),
                sha256: String::from("00"),
                size: 1,
            },
        );
        let mut manifest = Manifest {
            version: version.to_string(),
            protocol,
            pub_date: String::from("2026-11-21T00:00:00Z"),
            artifacts,
            signature: String::new(),
        };
        manifest.sign(&SEED).unwrap();
        manifest
    }

    #[test]
    fn versions_compare_as_semver() {
        assert!(is_newer("1.0.1", "1.0.0"));
        assert!(is_newer("1.10.0", "1.9.9"));
        assert!(is_newer("1.0.0", "1.0.0-rc.1"));
        assert!(!is_newer("1.0.0", "1.0.0"));
        assert!(!is_newer("0.9.0", "1.0.0"));
        assert!(!is_newer("garbage", "1.0.0"));
    }

    #[test]
    fn only_a_newer_signed_release_for_this_platform_is_offered() {
        let key = manifest::public_key(&SEED);
        let newer = signed("1.0.1", PROTOCOL);
        assert!(matches!(
            evaluate(&newer, &key, "1.0.0", Some("editar-linux-x64")),
            Ok(Check::Available(release)) if release.version == "1.0.1"
        ));
        assert_eq!(
            evaluate(&newer, &key, "1.0.0", Some("editar-windows-x64")),
            Ok(Check::UpToDate)
        );
        assert_eq!(
            evaluate(&newer, &key, "1.0.1", Some("editar-linux-x64")),
            Ok(Check::UpToDate)
        );
        assert_eq!(
            evaluate(&newer, &key, "1.0.0", None),
            Ok(Check::Unsupported)
        );
        assert!(evaluate(&signed("1.0.1", 2), &key, "1.0.0", Some("editar-linux-x64")).is_err());
        assert!(evaluate(&newer, PUBLIC_KEY, "1.0.0", Some("editar-linux-x64")).is_err());
    }
}
