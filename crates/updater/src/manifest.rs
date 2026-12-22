use std::collections::BTreeMap;

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};

pub const PROTOCOL: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artifact {
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub version: String,
    pub protocol: u32,
    pub pub_date: String,
    pub artifacts: BTreeMap<String, Artifact>,
    #[serde(default)]
    pub signature: String,
}

fn plain(field: &str) -> bool {
    !field.contains(['\n', '\r', '\t'])
}

impl Manifest {
    pub fn canonical(&self) -> String {
        let mut out = String::from("editar-update-v1\n");
        out.push_str(&format!("version={}\n", self.version));
        out.push_str(&format!("protocol={}\n", self.protocol));
        out.push_str(&format!("pub_date={}\n", self.pub_date));
        for (kind, artifact) in &self.artifacts {
            out.push_str(&format!(
                "{kind}\t{}\t{}\t{}\n",
                artifact.url, artifact.sha256, artifact.size
            ));
        }
        out
    }

    fn well_formed(&self) -> bool {
        plain(&self.version)
            && plain(&self.pub_date)
            && self.artifacts.iter().all(|(kind, artifact)| {
                plain(kind) && plain(&artifact.url) && plain(&artifact.sha256)
            })
    }

    pub fn sign(&mut self, seed: &[u8; 32]) -> Result<(), String> {
        if !self.well_formed() {
            return Err(String::from(
                "manifest fields must not contain tabs or line breaks",
            ));
        }
        let key = SigningKey::from_bytes(seed);
        self.signature = hex::encode(key.sign(self.canonical().as_bytes()).to_bytes());
        Ok(())
    }

    pub fn verify(&self, public_key: &str) -> Result<(), String> {
        let key = VerifyingKey::from_bytes(&decode_key(public_key)?)
            .map_err(|_| String::from("the update key is invalid"))?;
        let signature: [u8; 64] = hex::decode(self.signature.trim())
            .map_err(|_| String::from("the update signature is not hex"))?
            .try_into()
            .map_err(|_| String::from("the update signature must be 64 bytes"))?;
        if !self.well_formed() {
            return Err(String::from("the update manifest is malformed"));
        }
        key.verify(
            self.canonical().as_bytes(),
            &Signature::from_bytes(&signature),
        )
        .map_err(|_| String::from("the update manifest signature is invalid"))
    }
}

pub fn decode_key(text: &str) -> Result<[u8; 32], String> {
    hex::decode(text.trim())
        .map_err(|_| String::from("the update key is not hex"))?
        .try_into()
        .map_err(|_| String::from("the update key must be 32 bytes"))
}

pub fn public_key(seed: &[u8; 32]) -> String {
    hex::encode(SigningKey::from_bytes(seed).verifying_key().to_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEED: [u8; 32] = [7; 32];

    fn sample() -> Manifest {
        let mut artifacts = BTreeMap::new();
        artifacts.insert(
            String::from("editar-linux-x64"),
            Artifact {
                url: String::from("https://example.test/EditAR-x86_64.AppImage"),
                sha256: String::from("ab"),
                size: 3,
            },
        );
        Manifest {
            version: String::from("1.0.1"),
            protocol: PROTOCOL,
            pub_date: String::from("2026-11-21T00:00:00Z"),
            artifacts,
            signature: String::new(),
        }
    }

    #[test]
    fn the_signed_text_never_changes() {
        assert_eq!(
            sample().canonical(),
            "editar-update-v1\nversion=1.0.1\nprotocol=1\npub_date=2026-11-21T00:00:00Z\n\
             editar-linux-x64\thttps://example.test/EditAR-x86_64.AppImage\tab\t3\n"
        );
    }

    #[test]
    fn signed_manifests_verify_and_tampering_is_caught() {
        let mut manifest = sample();
        manifest.sign(&SEED).unwrap();
        let key = public_key(&SEED);
        manifest.verify(&key).unwrap();

        let mut moved = manifest.clone();
        moved.artifacts.get_mut("editar-linux-x64").unwrap().url =
            String::from("https://evil.test/x");
        assert!(moved.verify(&key).is_err());

        let mut older = manifest.clone();
        older.version = String::from("9.9.9");
        assert!(older.verify(&key).is_err());

        assert!(manifest.verify(&public_key(&[8; 32])).is_err());
    }

    #[test]
    fn line_breaks_cannot_forge_canonical_lines() {
        let mut manifest = sample();
        manifest.version = String::from("1.0.1\nprotocol=1");
        assert!(manifest.sign(&SEED).is_err());
    }
}
