//! `openshell keys | trust | sign | pull | push | update --install`: signed app bundles,
//! distribution through feeds and updates.

use super::load_project;
use crate::output::{self, bold, cyan, dim};
use anyhow::{bail, Context, Result};
use openshell_core::{bundle, distribute, pq, sign};
use std::path::{Path, PathBuf};

pub fn keys_generate(out: Option<PathBuf>, force: bool) -> Result<()> {
    let path = out.unwrap_or_else(sign::default_key_path);
    let public = sign::generate(&path, force)?;
    output::ok(&format!("signing key: {}", bold(&path.display().to_string())));
    println!("  {}", dim("keep it secret and backed up; in CI pass it as OPENSHELL_SIGNING_KEY"));
    println!("\n{} {}", dim("public key"), dim(&format!("(id {}):", public.id())));
    println!("{public}");
    println!(
        "\n  {} {}",
        dim("let installed apps accept your updates:"),
        cyan(r#""package": { "trusted_keys": ["osk1:…"], "auto_update": "install" }"#)
    );
    Ok(())
}

pub fn keys_show(key: Option<&Path>) -> Result<()> {
    match sign::load_signing_key(key)? {
        Some(k) => {
            let p = k.public_key();
            println!("{} {}", dim("id"), p.id());
            println!("{p}");
            Ok(())
        }
        None => bail!("no signing key (create one with `openshell keys generate`)"),
    }
}

pub fn trust_add(key: &str, name: Option<String>) -> Result<()> {
    let parsed = pq::PublicKey::parse(key)?;
    let name = name.unwrap_or_else(|| parsed.id());
    sign::trust_add(&name, key)?;
    output::ok(&format!("trusted {} ({})", bold(&name), parsed.id()));
    Ok(())
}

pub fn trust_list() -> Result<()> {
    let list = sign::trusted_keys();
    if list.is_empty() {
        println!("no trusted keys (add one with `openshell trust add osk1:…`)");
    }
    for k in list {
        let id = pq::PublicKey::parse(&k.key).map(|p| p.id()).unwrap_or_else(|_| "invalid".into());
        println!("  {:<20} {} {}", bold(&k.name), id, dim(&k.added.format("%Y-%m-%d").to_string()));
    }
    Ok(())
}

pub fn trust_remove(what: &str) -> Result<()> {
    if sign::trust_remove(what)? {
        output::ok(&format!("removed {what}"));
        Ok(())
    } else {
        bail!("no trusted key named `{what}`")
    }
}

pub fn sign(file: &Path, key: Option<&Path>) -> Result<()> {
    let Some(k) = sign::load_signing_key(key)? else {
        bail!("no signing key (create one with `openshell keys generate`)");
    };
    let s = sign::sign_bundle(file, &k)?;
    output::ok(&format!("signed {} {} → {}", s.identifier, s.version, sign::sig_path(file).display()));
    Ok(())
}

pub async fn pull(source: &str, trust: &[String], allow_unsigned: bool, start: bool) -> Result<()> {
    let extra: Vec<pq::PublicKey> = trust.iter().map(|k| pq::PublicKey::parse(k)).collect::<Result<_>>()?;
    let pulled = distribute::pull(source, &extra, allow_unsigned, &bundle::apps_dir()).await?;
    match &pulled.signer {
        Some(k) => output::ok(&format!("signature valid (ML-DSA-65 + Ed25519), key {}", k.id())),
        None => output::warn("installed WITHOUT a signature (--allow-unsigned)"),
    }
    output::ok(&format!(
        "installed {} {} → {}",
        bold(&pulled.manifest.app),
        pulled.manifest.version,
        pulled.dir.display()
    ));
    if start {
        return super::run::run(&pulled.dir, openshell_core::config::Mode::Production, true, false).await;
    }
    println!(
        "  {} {}",
        dim("start:"),
        cyan(&format!("openshell start --headless -p \"{}\"", pulled.dir.display()))
    );
    Ok(())
}

pub async fn push(
    dir: &Path,
    destination: &str,
    bundle_file: Option<PathBuf>,
    headers: &[String],
) -> Result<()> {
    let file = match bundle_file {
        Some(f) => f,
        None => {
            let project = load_project(dir)?;
            let out = project.root.join("dist");
            let f = bundle::create(&project, &out)?;
            output::ok(&format!("app bundle: {}", f.display()));
            f
        }
    };
    if !sign::sig_path(&file).is_file() {
        match sign::load_signing_key(None)? {
            Some(k) => {
                sign::sign_bundle(&file, &k)?;
                output::ok(&format!("signed with key {}", k.public_key().id()));
            }
            None => output::warn(
                "the bundle is not signed: users need --allow-unsigned (openshell keys generate)",
            ),
        }
    }
    let headers: Vec<(String, String)> = headers
        .iter()
        .map(|h| {
            h.split_once(':')
                .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
                .with_context(|| format!("expected `Name: value`, got `{h}`"))
        })
        .collect::<Result<_>>()?;
    for w in distribute::push(&file, destination, &headers).await? {
        println!("  {} {w}", dim("wrote"));
    }
    output::ok(&format!("published to {destination}"));
    println!(
        "  {} {}",
        dim("install elsewhere:"),
        cyan(&format!("openshell pull {}/downloads.json", destination.trim_end_matches(['/', '\\'])))
    );
    Ok(())
}

/// `openshell update --install` for an installed bundle.
pub async fn update_install(dir: &Path) -> Result<()> {
    let project = load_project(dir)?;
    match distribute::stage_update(&project).await? {
        None => {
            output::ok(&format!("{} is up to date", project.config.app.name));
            Ok(())
        }
        Some(version) => {
            let running = openshell_core::state::ControlClient::connect(&project.state_dir()).await.is_ok();
            if running {
                output::ok(&format!("{version} downloaded and verified; it is installed at the next start"));
            } else if let Some(m) = {
                // the app directory is replaced: do not stand in it (Windows locks it)
                if let Some(parent) = project.root.parent() {
                    let _ = std::env::set_current_dir(parent);
                }
                distribute::apply_pending(&project.root)?
            } {
                output::ok(&format!("updated {} to {}", m.app, m.version));
            }
            Ok(())
        }
    }
}
