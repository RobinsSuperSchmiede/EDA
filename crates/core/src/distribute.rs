//! Distribution of app bundles: `openshell pull` / `push` and automatic updates.
//!
//! * **Store** – downloaded bundles are kept content-addressed in
//!   `~/.openshell/store/sha256/<hash>.osapp`; the same bundle is downloaded once.
//! * **Feeds** – a directory or web server with `downloads.json` (`openshell release
//!   manifest`, `openshell push`) is both a download page and an update feed
//!   (`package.update_url`).
//! * **Trust** – nothing is installed unless its post-quantum signature verifies against a
//!   trusted key ([`crate::sign`]); `--allow-unsigned` exists for local development only.
//! * **Updates** – with `package.auto_update: install` an installed app downloads and verifies
//!   a newer signed bundle in the background; it is installed at the next start (no files
//!   change under a running app), keeping the app's data.

use crate::bundle::{self, BundleManifest};
use crate::pq::PublicKey;
use crate::release::{self, Downloads};
use crate::sign::{self, BundleSignature};
use anyhow::{anyhow, bail, Context, Result};
use openshell_config::Project;
use std::path::{Path, PathBuf};

fn store_dir() -> PathBuf {
    bundle::openshell_home().join("store").join("sha256")
}

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder().timeout(std::time::Duration::from_secs(600)).build()?)
}

fn is_url(s: &str) -> bool {
    s.starts_with("https://") || s.starts_with("http://")
}

/// A bundle to install: local file, its signature (if any) and the hash the source announced.
pub struct Fetched {
    pub file: PathBuf,
    pub signature: Option<BundleSignature>,
    pub expected_sha256: Option<String>,
}

async fn download_to_store(url: &str) -> Result<PathBuf> {
    let resp = client()?.get(url).send().await.with_context(|| format!("cannot reach {url}"))?;
    let resp = resp.error_for_status().with_context(|| format!("cannot download {url}"))?;
    let bytes = resp.bytes().await?;
    let dir = store_dir();
    std::fs::create_dir_all(&dir)?;
    let hash = crate::pq::hex(&crate::pq::sha256(&bytes));
    let path = dir.join(format!("{hash}.{}", bundle::EXTENSION));
    if !path.is_file() {
        let tmp = dir.join(format!(".{hash}.part"));
        std::fs::write(&tmp, &bytes)?;
        std::fs::rename(&tmp, &path)?;
    }
    Ok(path)
}

async fn get_signature(url: &str) -> Result<Option<BundleSignature>> {
    let resp = client()?.get(url).send().await?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    Ok(Some(resp.error_for_status()?.json().await.context("invalid bundle signature")?))
}

/// The bundle entry of a feed and its absolute URL.
fn bundle_entry(feed_url: &str, d: &Downloads) -> Result<(String, release::Download)> {
    let entry = d
        .downloads
        .iter()
        .find(|x| x.kind == "bundle")
        .cloned()
        .ok_or_else(|| anyhow!("the feed has no app bundle (.osapp)"))?;
    let url = reqwest::Url::parse(feed_url)?.join(&entry.url)?.to_string();
    Ok((url, entry))
}

/// Get a bundle from a local path, a bundle URL or a feed (`…/downloads.json`).
pub async fn fetch(src: &str) -> Result<Fetched> {
    if !is_url(src) {
        let file = PathBuf::from(src);
        if !file.is_file() {
            bail!("{} does not exist", file.display());
        }
        let sig = sign::sig_path(&file);
        let signature = if sig.is_file() { Some(sign::read_sig(&sig)?) } else { None };
        return Ok(Fetched { file, signature, expected_sha256: None });
    }
    if src.ends_with(".json") {
        let d: Downloads = client()?
            .get(src)
            .send()
            .await
            .with_context(|| format!("cannot reach {src}"))?
            .error_for_status()?
            .json()
            .await
            .context("not a downloads.json")?;
        let (url, entry) = bundle_entry(src, &d)?;
        let file = download_to_store(&url).await?;
        let signature = match entry.signature {
            Some(s) => Some(s),
            None => get_signature(&format!("{url}.sig")).await?,
        };
        return Ok(Fetched { file, signature, expected_sha256: Some(entry.sha256) });
    }
    let file = download_to_store(src).await?;
    let signature = get_signature(&format!("{src}.sig")).await?;
    Ok(Fetched { file, signature, expected_sha256: None })
}

/// Verify a fetched bundle: announced hash, signature, trust.
pub fn verify(
    f: &Fetched,
    trusted: &[PublicKey],
    allow_unsigned: bool,
) -> Result<(BundleManifest, Option<PublicKey>)> {
    if let Some(expected) = &f.expected_sha256 {
        let (actual, _) = sign::sha256_file(&f.file)?;
        if &actual != expected {
            bail!("the downloaded bundle does not match the SHA-256 in the feed");
        }
    }
    match &f.signature {
        Some(sig) => {
            let (key, m) = sign::verify_bundle(&f.file, sig, trusted)?;
            Ok((m, Some(key)))
        }
        None if allow_unsigned => Ok((bundle::read_manifest(&f.file)?, None)),
        None => bail!(
            "the bundle is not signed; only install it if you built it yourself (--allow-unsigned). \
             Publishers sign with `openshell keys generate` + `openshell package --target bundle`"
        ),
    }
}

pub struct Pulled {
    pub manifest: BundleManifest,
    pub dir: PathBuf,
    pub signer: Option<PublicKey>,
}

/// `openshell pull`: fetch, verify against `extra_trust` and the user's trusted keys, install.
pub async fn pull(
    src: &str,
    extra_trust: &[PublicKey],
    allow_unsigned: bool,
    apps_dir: &Path,
) -> Result<Pulled> {
    let f = fetch(src).await?;
    let mut trusted = sign::trusted_public_keys();
    trusted.extend(extra_trust.iter().cloned());
    let (_, signer) = verify(&f, &trusted, allow_unsigned)?;
    let (manifest, dir) = bundle::install(&f.file, apps_dir)?;
    Ok(Pulled { manifest, dir, signer })
}

/// `openshell push`: publish a bundle (and its signature) into a feed – a directory or a web
/// server accepting `PUT` – and update the feed's `downloads.json`. Returns what was written.
pub async fn push(bundle_path: &Path, dest: &str, headers: &[(String, String)]) -> Result<Vec<String>> {
    let m = bundle::read_manifest(bundle_path)?;
    let sig_file = sign::sig_path(bundle_path);
    let signature = if sig_file.is_file() { Some(sign::read_sig(&sig_file)?) } else { None };
    let name =
        bundle_path.file_name().ok_or_else(|| anyhow!("invalid bundle path"))?.to_string_lossy().to_string();
    let (sha256, size) = sign::sha256_file(bundle_path)?;
    let entry = release::Download {
        platform: "any".into(),
        arch: None,
        kind: "bundle".into(),
        file: name.clone(),
        url: name.clone(),
        size,
        sha256,
        signature: signature.clone(),
    };
    let merge = |old: Option<Downloads>| -> Downloads {
        let mut d = old.filter(|d| d.app == m.app).unwrap_or(Downloads {
            app: m.app.clone(),
            version: m.version.clone(),
            notes: None,
            downloads: vec![],
        });
        if !release::newer(&d.version, &m.version) {
            d.version = m.version.clone();
        }
        d.downloads.retain(|x| x.kind != "bundle");
        d.downloads.push(entry.clone());
        d
    };
    let mut written = Vec::new();
    if is_url(dest) {
        let base = format!("{}/", dest.trim_end_matches('/'));
        let c = client()?;
        let put = |url: String, body: Vec<u8>| {
            let mut r = c.put(&url).body(body);
            for (k, v) in headers {
                r = r.header(k, v);
            }
            async move {
                r.send().await.with_context(|| format!("cannot upload to {url}"))?.error_for_status()?;
                anyhow::Ok(url)
            }
        };
        written.push(put(format!("{base}{name}"), std::fs::read(bundle_path)?).await?);
        if signature.is_some() {
            written.push(put(format!("{base}{name}.sig"), std::fs::read(&sig_file)?).await?);
        }
        let old = c.get(format!("{base}{}", release::MANIFEST_FILE)).send().await.ok();
        let old = match old {
            Some(r) if r.status().is_success() => r.json::<Downloads>().await.ok(),
            _ => None,
        };
        let feed = merge(old);
        written
            .push(put(format!("{base}{}", release::MANIFEST_FILE), serde_json::to_vec_pretty(&feed)?).await?);
    } else {
        let dir = PathBuf::from(dest);
        std::fs::create_dir_all(&dir)?;
        let target = dir.join(&name);
        std::fs::copy(bundle_path, &target).with_context(|| format!("cannot write {}", target.display()))?;
        written.push(target.display().to_string());
        if signature.is_some() {
            let t = sign::sig_path(&target);
            std::fs::copy(&sig_file, &t)?;
            written.push(t.display().to_string());
        }
        let manifest = dir.join(release::MANIFEST_FILE);
        let old = std::fs::read_to_string(&manifest).ok().and_then(|t| serde_json::from_str(&t).ok());
        release::write(&dir, &merge(old))?;
        written.push(manifest.display().to_string());
    }
    Ok(written)
}

// --- automatic updates ----------------------------------------------------------------------

/// Where a verified update waits for the next start: `<apps>/.updates/<identifier>.osapp`.
fn pending_path(apps_dir: &Path, identifier: &str) -> PathBuf {
    apps_dir.join(".updates").join(format!("{identifier}.{}", bundle::EXTENSION))
}

/// The manifest of the installed bundle `project_root` belongs to, and the apps directory.
fn installed_bundle(project_root: &Path) -> Option<(BundleManifest, PathBuf)> {
    let text = std::fs::read_to_string(project_root.join(bundle::MANIFEST)).ok()?;
    let m: BundleManifest = serde_json::from_str(&text).ok()?;
    let apps = project_root.parent()?.to_path_buf();
    Some((m, apps))
}

fn app_trusted_keys(project: &Project) -> Vec<PublicKey> {
    project.config.package.trusted_keys.iter().filter_map(|k| PublicKey::parse(k).ok()).collect()
}

/// Check the feed and, if a newer signed bundle exists, download and verify it and keep it for
/// the next start. Returns the staged version.
pub async fn stage_update(project: &Project) -> Result<Option<String>> {
    let Some((installed, apps)) = installed_bundle(&project.root) else {
        bail!("automatic installation works for installed app bundles (`openshell install` / `pull`)");
    };
    let url = project.config.package.update_url.clone().ok_or_else(|| anyhow!("no package.update_url"))?;
    let trusted = app_trusted_keys(project);
    if trusted.is_empty() {
        bail!("no package.trusted_keys: updates are only installed when signed by the publisher");
    }
    let feed_url = if url.ends_with(".json") {
        url
    } else {
        format!("{}/{}", url.trim_end_matches('/'), release::MANIFEST_FILE)
    };
    let f = fetch(&feed_url).await?;
    let (m, _) = verify(&f, &trusted, false)?;
    if m.identifier != installed.identifier {
        bail!("the feed offers {}, not {}", m.identifier, installed.identifier);
    }
    if !release::newer(&m.version, &installed.version) {
        return Ok(None);
    }
    let pending = pending_path(&apps, &m.identifier);
    std::fs::create_dir_all(pending.parent().expect("parent"))?;
    std::fs::copy(&f.file, &pending)?;
    let sig = f.signature.expect("verified bundles are signed");
    std::fs::write(sign::sig_path(&pending), serde_json::to_vec_pretty(&sig)?)?;
    Ok(Some(m.version))
}

/// Install a staged update before the app starts. The signature is checked again against the
/// keys the *installed* version trusts. Returns the new manifest if an update was applied.
pub fn apply_pending(project_root: &Path) -> Result<Option<BundleManifest>> {
    let Some((installed, apps)) = installed_bundle(project_root) else { return Ok(None) };
    let pending = pending_path(&apps, &installed.identifier);
    if !pending.is_file() {
        return Ok(None);
    }
    let result = (|| {
        let project = Project::load(project_root)?;
        let sig = sign::read_sig(&sign::sig_path(&pending))?;
        let (_, m) = sign::verify_bundle(&pending, &sig, &app_trusted_keys(&project))?;
        if m.identifier != installed.identifier || !release::newer(&m.version, &installed.version) {
            return Ok(None);
        }
        let (m, _) = bundle::install(&pending, &apps)?;
        Ok(Some(m))
    })();
    let _ = std::fs::remove_file(&pending);
    let _ = std::fs::remove_file(sign::sig_path(&pending));
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pq::SigningKey;

    fn bundle_for(dir: &Path, version: &str, extra: &str) -> PathBuf {
        let src = dir.join(format!("src-{version}"));
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            src.join("openshell.json"),
            format!(r#"{{ "version": 1, "app": {{ "name": "Feed App", "version": "{version}" }}{extra} }}"#),
        )
        .unwrap();
        std::fs::write(src.join("hello.txt"), format!("v{version}")).unwrap();
        let project = Project::load(&src).unwrap();
        bundle::create(&project, &dir.join("out")).unwrap()
    }

    #[tokio::test]
    async fn push_to_a_directory_pull_and_update() {
        let dir = tempfile::tempdir().unwrap();
        let key = SigningKey::generate();
        let public = key.public_key().to_string();
        let extra = format!(
            r#", "package": {{ "update_url": "{}", "trusted_keys": ["{public}"], "auto_update": "install" }}"#,
            "http://127.0.0.1:1/downloads.json"
        );
        let feed = dir.path().join("feed");
        let apps = dir.path().join("apps");

        // v1: signed, pushed into a feed directory, pulled from there (local path)
        let v1 = bundle_for(dir.path(), "1.0.0", &extra);
        sign::sign_bundle(&v1, &key).unwrap();
        let written = push(&v1, feed.to_str().unwrap(), &[]).await.unwrap();
        assert_eq!(written.len(), 3, "{written:?}");
        let d: Downloads =
            serde_json::from_str(&std::fs::read_to_string(feed.join("downloads.json")).unwrap()).unwrap();
        assert_eq!(d.version, "1.0.0");
        assert!(d.downloads[0].signature.is_some());

        let local = feed.join(v1.file_name().unwrap());
        // unsigned or untrusted: refused
        assert!(pull(local.to_str().unwrap(), &[], false, &apps).await.is_err());
        let pulled = pull(local.to_str().unwrap(), &[key.public_key()], false, &apps).await.unwrap();
        assert_eq!(pulled.manifest.version, "1.0.0");
        assert_eq!(pulled.signer, Some(key.public_key()));
        std::fs::create_dir_all(pulled.dir.join(".openshell/data")).unwrap();
        std::fs::write(pulled.dir.join(".openshell/data/keep.db"), "data").unwrap();

        // v2 staged by hand (what stage_update does after downloading), applied at start
        let v2 = bundle_for(dir.path(), "2.0.0", &extra);
        sign::sign_bundle(&v2, &key).unwrap();
        let pending = pending_path(&apps, &pulled.manifest.identifier);
        std::fs::create_dir_all(pending.parent().unwrap()).unwrap();
        std::fs::copy(&v2, &pending).unwrap();
        std::fs::copy(sign::sig_path(&v2), sign::sig_path(&pending)).unwrap();
        let applied = apply_pending(&pulled.dir).unwrap().expect("applied");
        assert_eq!(applied.version, "2.0.0");
        assert_eq!(std::fs::read_to_string(pulled.dir.join("hello.txt")).unwrap(), "v2.0.0");
        assert_eq!(std::fs::read_to_string(pulled.dir.join(".openshell/data/keep.db")).unwrap(), "data");
        assert!(!pending.exists());

        // a pending update signed by another key is discarded
        let v3 = bundle_for(dir.path(), "3.0.0", &extra);
        sign::sign_bundle(&v3, &SigningKey::generate()).unwrap();
        std::fs::copy(&v3, &pending).unwrap();
        std::fs::copy(sign::sig_path(&v3), sign::sig_path(&pending)).unwrap();
        assert!(apply_pending(&pulled.dir).is_err());
        assert!(!pending.exists());
        assert_eq!(std::fs::read_to_string(pulled.dir.join("hello.txt")).unwrap(), "v2.0.0");
    }
}
