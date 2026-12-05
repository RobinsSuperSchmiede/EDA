//! Signed app bundles.
//!
//! A bundle `app-1.2.0.osapp` is signed in `app-1.2.0.osapp.sig` (JSON): identifier, version,
//! SHA-256 and size of the bundle, the publisher's public key and a hybrid ML-DSA-65 + Ed25519
//! signature over all of it ([`crate::pq`]). A bundle is accepted when the hash matches, both
//! signature halves verify and the key is trusted – by the app (`package.trusted_keys`, for
//! updates) or by the user (`openshell trust add`, for `openshell pull`).

use crate::bundle::{self, BundleManifest};
use crate::pq::{self, PublicKey, Signature, SigningKey};
use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};

/// Environment variable with a signing key (`osk1-secret:…`) or `@path` to one (CI secrets).
pub const KEY_ENV: &str = "OPENSHELL_SIGNING_KEY";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BundleSignature {
    pub format: u32,
    pub identifier: String,
    pub version: String,
    pub sha256: String,
    pub size: u64,
    /// The signer's public key (`osk1:…`).
    pub key: String,
    pub signature: Signature,
}

fn message(identifier: &str, version: &str, sha256: &str, size: u64) -> Vec<u8> {
    format!("openshell-bundle-v1\n{identifier}\n{version}\n{sha256}\n{size}").into_bytes()
}

/// `~/.openshell/keys/signing.key`
pub fn default_key_path() -> PathBuf {
    bundle::openshell_home().join("keys").join("signing.key")
}

/// The signing key from `OPENSHELL_SIGNING_KEY`, an explicit file, or the default location.
pub fn load_signing_key(explicit: Option<&Path>) -> Result<Option<SigningKey>> {
    if let Ok(v) = std::env::var(KEY_ENV) {
        let v = v.trim();
        if !v.is_empty() {
            return Ok(Some(match v.strip_prefix('@') {
                Some(path) => SigningKey::load(Path::new(path))?,
                None => SigningKey::decode(v)?,
            }));
        }
    }
    if let Some(p) = explicit {
        return Ok(Some(SigningKey::load(p)?));
    }
    let p = default_key_path();
    if p.is_file() {
        return Ok(Some(SigningKey::load(&p)?));
    }
    Ok(None)
}

/// Create a new signing key at `path`; refuses to replace an existing one unless `force`.
pub fn generate(path: &Path, force: bool) -> Result<PublicKey> {
    if path.exists() && !force {
        bail!("{} exists already (use --force to replace it – bundles signed with it can then no longer be updated)", path.display());
    }
    let key = SigningKey::generate();
    key.save(path)?;
    Ok(key.public_key())
}

pub fn sha256_file(path: &Path) -> Result<(String, u64)> {
    let mut f = std::fs::File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf = vec![0u8; 1 << 16];
    let mut size = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        ctx.update(&buf[..n]);
    }
    Ok((pq::hex(ctx.finish().as_ref()), size))
}

/// `<bundle>.sig`
pub fn sig_path(bundle: &Path) -> PathBuf {
    let mut s = bundle.as_os_str().to_os_string();
    s.push(".sig");
    PathBuf::from(s)
}

/// Sign a bundle and write `<bundle>.sig`.
pub fn sign_bundle(bundle_path: &Path, key: &SigningKey) -> Result<BundleSignature> {
    let m = bundle::read_manifest(bundle_path)?;
    let (sha256, size) = sha256_file(bundle_path)?;
    let signature = key.sign(&message(&m.identifier, &m.version, &sha256, size))?;
    let sig = BundleSignature {
        format: 1,
        identifier: m.identifier,
        version: m.version,
        sha256,
        size,
        key: key.public_key().to_string(),
        signature,
    };
    std::fs::write(sig_path(bundle_path), serde_json::to_vec_pretty(&sig)?)?;
    Ok(sig)
}

pub fn read_sig(path: &Path) -> Result<BundleSignature> {
    let text = std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    serde_json::from_str(&text).context("invalid bundle signature")
}

/// Check a bundle against its signature and the trusted keys; returns the signer and manifest.
pub fn verify_bundle(
    bundle_path: &Path,
    sig: &BundleSignature,
    trusted: &[PublicKey],
) -> Result<(PublicKey, BundleManifest)> {
    let (sha256, size) = sha256_file(bundle_path)?;
    if sha256 != sig.sha256 || size != sig.size {
        bail!("the bundle does not match its signature (SHA-256 or size differ): it was changed or damaged");
    }
    let m = bundle::read_manifest(bundle_path)?;
    if m.identifier != sig.identifier || m.version != sig.version {
        bail!(
            "the signature is for {} {}, the bundle is {} {}",
            sig.identifier,
            sig.version,
            m.identifier,
            m.version
        );
    }
    let key = PublicKey::parse(&sig.key)?;
    if !trusted.contains(&key) {
        bail!(
            "the bundle is signed by an untrusted key {} – if you trust its publisher: openshell trust add {}",
            key.id(),
            sig.key
        );
    }
    key.verify(&message(&sig.identifier, &sig.version, &sig.sha256, sig.size), &sig.signature)
        .map_err(|e| anyhow!("invalid signature: {e}"))?;
    Ok((key, m))
}

// --- keys the user trusts (`openshell trust`) ----------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TrustedKey {
    pub name: String,
    pub key: String,
    pub added: DateTime<Utc>,
}

pub fn trusted_file() -> PathBuf {
    bundle::openshell_home().join("trusted-keys.json")
}

pub fn trusted_keys() -> Vec<TrustedKey> {
    std::fs::read_to_string(trusted_file())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn trusted_public_keys() -> Vec<PublicKey> {
    trusted_keys().iter().filter_map(|k| PublicKey::parse(&k.key).ok()).collect()
}

fn save_trusted(list: &[TrustedKey]) -> Result<()> {
    let f = trusted_file();
    if let Some(d) = f.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(&f, serde_json::to_vec_pretty(list)?)?;
    Ok(())
}

pub fn trust_add(name: &str, key: &str) -> Result<PublicKey> {
    let k = PublicKey::parse(key)?;
    let mut list = trusted_keys();
    list.retain(|t| PublicKey::parse(&t.key).ok().as_ref() != Some(&k));
    list.push(TrustedKey { name: name.to_string(), key: k.to_string(), added: Utc::now() });
    save_trusted(&list)?;
    Ok(k)
}

/// Remove by name or key id; returns whether something was removed.
pub fn trust_remove(what: &str) -> Result<bool> {
    let mut list = trusted_keys();
    let before = list.len();
    list.retain(|t| t.name != what && PublicKey::parse(&t.key).map(|k| k.id() != what).unwrap_or(true));
    let removed = list.len() != before;
    if removed {
        save_trusted(&list)?;
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_bundle(dir: &Path, version: &str) -> PathBuf {
        std::fs::write(
            dir.join("openshell.json"),
            format!(r#"{{ "version": 1, "app": {{ "name": "Signed", "version": "{version}" }} }}"#),
        )
        .unwrap();
        let project = openshell_config::Project::load(dir).unwrap();
        bundle::create(&project, &dir.join("out")).unwrap()
    }

    #[test]
    fn sign_and_verify() {
        let dir = tempfile::tempdir().unwrap();
        let b = make_bundle(dir.path(), "1.0.0");
        let key = SigningKey::generate();
        let sig = sign_bundle(&b, &key).unwrap();
        let read = read_sig(&sig_path(&b)).unwrap();
        assert_eq!(read, sig);
        let (signer, m) = verify_bundle(&b, &read, &[key.public_key()]).unwrap();
        assert_eq!(signer, key.public_key());
        assert_eq!(m.version, "1.0.0");

        // untrusted key
        let other = SigningKey::generate().public_key();
        let err = verify_bundle(&b, &read, &[other]).unwrap_err().to_string();
        assert!(err.contains("untrusted key"), "{err}");

        // a signature for another version does not fit
        let mut wrong = read.clone();
        wrong.version = "9.9.9".into();
        assert!(verify_bundle(&b, &wrong, &[key.public_key()]).is_err());

        // a changed bundle
        let mut bytes = std::fs::read(&b).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xff;
        std::fs::write(&b, bytes).unwrap();
        let err = verify_bundle(&b, &read, &[key.public_key()]).unwrap_err().to_string();
        assert!(err.contains("changed or damaged"), "{err}");
    }
}
