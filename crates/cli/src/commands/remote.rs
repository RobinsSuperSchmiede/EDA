//! `openshell remote` – the remote gateway: status, device pairing (with QR code), revoking,
//! unblocking addresses.

use super::connect;
use crate::output::{self, bold, cyan, dim, yellow};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::Path;

pub enum Action {
    Show,
    Pair { device: String, qr: bool, scopes: Vec<String> },
    Devices,
    Revoke { device: String },
    Unblock { address: String },
}

/// The pairing URI from the argument, or from a file with `@path`.
fn pairing(arg: &str) -> Result<openshell_core::remote::client::Pairing> {
    let text = match arg.strip_prefix('@') {
        Some(path) => std::fs::read_to_string(path).with_context(|| format!("cannot read {path}"))?,
        None => arg.to_string(),
    };
    openshell_core::remote::client::Pairing::parse(&text)
}

fn remote_client(arg: &str, compatible: bool) -> Result<openshell_core::remote::client::RemoteClient> {
    openshell_core::remote::client::RemoteClient::new(pairing(arg)?, compatible)
}

/// `openshell remote connect`: MCP over stdio to a remote app (stdout carries only JSON-RPC).
pub async fn connect_mcp(arg: &str, compatible: bool) -> Result<()> {
    let client = remote_client(arg, compatible)?;
    openshell_core::remote::client::serve_mcp(client).await
}

/// `openshell remote tunnel <service>`.
pub async fn tunnel(arg: &str, service: &str, bind: &str, port: u16, compatible: bool) -> Result<()> {
    let client = std::sync::Arc::new(remote_client(arg, compatible)?);
    let ip: std::net::IpAddr = bind.parse().with_context(|| format!("`{bind}` is not an IP address"))?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let app = client.pairing.app.clone().unwrap_or_else(|| "the remote app".into());
    let service_name = service.to_string();
    let task = tokio::spawn(openshell_core::remote::client::tunnel(
        client,
        service_name,
        std::net::SocketAddr::new(ip, port),
        Some(tx),
    ));
    if let Ok(addr) = rx.await {
        println!("{} {} {} {service} on {app}", bold("tunnel"), cyan(&addr.to_string()), dim("→"));
        println!("  {}", dim("post-quantum TLS, both sides authenticated; Ctrl+C stops the tunnel"));
    }
    task.await??;
    Ok(())
}

/// `openshell remote check`.
pub async fn check(arg: &str, compatible: bool, as_json: bool) -> Result<()> {
    let client = remote_client(arg, compatible)?;
    let r = openshell_core::remote::client::check(&client).await?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&r)?);
        return Ok(());
    }
    let yes_no = |b: bool, yes: &str, no: &str| if b { output::green(yes) } else { yellow(no) };
    println!("{} {}", bold("remote app"), r["app"].as_str().unwrap_or("?"));
    println!("  {} {}", dim("url:            "), r["url"].as_str().unwrap_or(""));
    println!(
        "  {} {} {}",
        dim("key exchange:   "),
        r["key_exchange"].as_str().unwrap_or("none (plain HTTP)"),
        yes_no(r["post_quantum"] == true, "(post-quantum hybrid)", "(classical: not quantum-safe)")
    );
    println!("  {} {}", dim("cipher:         "), r["cipher_suite"].as_str().unwrap_or("-"));
    println!(
        "  {} {}",
        dim("authentication: "),
        yes_no(
            r["gateway_authenticated"] == true,
            "both sides proved the pairing secret for this connection",
            "bearer token (compatible mode)"
        )
    );
    let n = r["functions"].as_array().map(|a| a.len()).unwrap_or(0);
    println!("  {} {n}", dim("functions:      "));
    for e in r["exposed"].as_array().into_iter().flatten() {
        println!(
            "  {} {} {}",
            dim("exposed:        "),
            e["service"].as_str().unwrap_or("?"),
            dim(&format!("({})", e["protocol"].as_str().unwrap_or("?")))
        );
    }
    Ok(())
}

pub async fn run(dir: &Path, action: Action) -> Result<()> {
    let client = connect(dir).await?;
    let r = client.get("/v1/remote").await?;
    if r["enabled"].as_bool() != Some(true) {
        println!("the remote gateway is off");
        println!(
            "\n  {} set {} in openshell.json and restart the app",
            dim("enable it:"),
            cyan(r#""runtime": { "remote": { "enabled": true } }"#)
        );
        if matches!(action, Action::Show) {
            return Ok(());
        }
        bail!("the remote gateway is off");
    }
    match action {
        Action::Show => show(&r),
        Action::Pair { device, qr, scopes } => {
            let scopes: Vec<String> =
                scopes.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            let p = client.post("/v1/remote/devices", &json!({ "name": device, "scopes": scopes })).await?;
            pair(&p, qr)
        }
        Action::Devices => {
            let d = client.get("/v1/remote/devices").await?;
            devices(&d);
            Ok(())
        }
        Action::Revoke { device } => {
            client.post(&format!("/v1/remote/devices/{device}/revoke"), &json!({})).await?;
            output::ok(&format!("revoked `{device}`: its token no longer works"));
            Ok(())
        }
        Action::Unblock { address } => {
            let u = client.post("/v1/remote/unblock", &json!({ "address": address })).await?;
            if u["ok"].as_bool() == Some(true) {
                output::ok(&format!("{address} is no longer blocked"));
            } else {
                println!("{address} was not blocked");
            }
            Ok(())
        }
    }
}

fn mcp_snippet(url: &Value, token: &str) -> Result<String> {
    Ok(serde_json::to_string_pretty(&json!({
        "url": url,
        "headers": { "Authorization": format!("Bearer {token}") }
    }))?)
}

fn show(r: &Value) -> Result<()> {
    println!(
        "{} {}",
        bold("remote gateway"),
        dim(&format!("listening on {}:{}", r["bind"].as_str().unwrap_or("?"), r["port"]))
    );
    for url in r["urls"].as_array().into_iter().flatten() {
        println!("  {} {}", dim("url:     "), url.as_str().unwrap_or(""));
    }
    println!("  {} {}", dim("mcp:     "), r["mcp_url"].as_str().unwrap_or(""));
    match r["tls_fingerprint"].as_str() {
        Some(fp) => {
            let kind =
                if r["self_signed"].as_bool() == Some(true) { "self-signed, pin it" } else { "certificate" };
            println!("  {} {} {}", dim("tls:     "), fp, dim(&format!("({kind})")));
        }
        None => println!("  {} {}", dim("tls:     "), dim("off – plain HTTP, use a trusted network or VPN")),
    }
    if r["security"] == "post-quantum" {
        println!(
            "  {} post-quantum (TLS 1.3, X25519MLKEM768, channel-bound login: `openshell remote connect`)",
            dim("security:")
        );
    }
    let allow: Vec<&str> = r["allow"].as_array().into_iter().flatten().filter_map(|a| a.as_str()).collect();
    println!(
        "  {} {}",
        dim("allow:   "),
        if allow.is_empty() { dim("everyone who reaches the port") } else { allow.join(", ") }
    );
    for e in r["exposed"].as_array().into_iter().flatten() {
        println!(
            "  {} {:<12} {} {}",
            dim("exposed: "),
            e["service"].as_str().unwrap_or("?"),
            e["url"].as_str().unwrap_or(""),
            dim(&format!("(login: {})", e["auth"].as_str().unwrap_or("?")))
        );
    }
    let blocked: Vec<&str> =
        r["blocked"].as_array().into_iter().flatten().filter_map(|a| a.as_str()).collect();
    if !blocked.is_empty() {
        println!("  {} {}", dim("blocked: "), yellow(&blocked.join(", ")));
    }
    devices(&json!({ "devices": r["devices"] }));
    match r["token"].as_str() {
        Some(token) => {
            println!("\n  {} {}", dim("shared token:"), yellow(token));
            println!("\n{}", dim("MCP client configuration (streamable HTTP):"));
            println!("{}", mcp_snippet(&r["mcp_url"], token)?);
            println!(
                "\n{}",
                dim("Anyone with the shared token can use the app. Prefer one token per device: `openshell remote pair <device>`.\nDelete .openshell/data/remote-token to revoke the shared token.")
            );
        }
        None => println!("\n{}", dim("shared token off: pair devices with `openshell remote pair <device>`")),
    }
    Ok(())
}

fn devices(d: &Value) {
    let list = d["devices"].as_array().cloned().unwrap_or_default();
    if list.is_empty() {
        println!("  {} {}", dim("devices: "), dim("none paired"));
        return;
    }
    for dev in list {
        println!(
            "  {} {:<16} {}",
            dim("device:  "),
            dev["name"].as_str().unwrap_or("?"),
            dim(&format!(
                "paired {} · last seen {} · scopes: {}",
                dev["paired_at"].as_str().and_then(|s| s.get(..16)).unwrap_or("?"),
                dev["last_seen"].as_str().and_then(|s| s.get(..16)).unwrap_or("never"),
                match dev["scopes"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>())
                {
                    Some(l) if !l.is_empty() => l.join(", "),
                    _ => "all granted".to_string(),
                }
            ))
        );
    }
}

fn pair(p: &Value, qr: bool) -> Result<()> {
    let token = p["token"].as_str().unwrap_or_default();
    output::ok(&format!("paired `{}`", p["name"].as_str().unwrap_or("?")));
    println!("  {} {}", dim("token:"), yellow(token));
    println!("  {} {}", dim("mcp:  "), p["mcp_url"].as_str().unwrap_or(""));
    if let Some(fp) = p["tls_fingerprint"].as_str() {
        println!("  {} {}", dim("tls:  "), fp);
    }
    for e in p["exposed"].as_array().into_iter().flatten() {
        let url = e["url"].as_str().unwrap_or("");
        if e["auth"] == "token" {
            println!("  {} {url}/?openshell_token={token}", dim("open: "));
        } else {
            println!("  {} {url}", dim("open: "));
        }
    }
    println!("\n{}", dim("MCP client configuration (streamable HTTP):"));
    println!("{}", mcp_snippet(&p["mcp_url"], token)?);
    let uri = p["pairing_uri"].as_str().unwrap_or_default();
    if qr {
        match qr_text(uri) {
            Some(code) => {
                println!("\n{}", dim("Scan with the OpenShell app on the other device:"));
                println!("{code}");
            }
            None => output::warn("the pairing data is too long for a QR code"),
        }
    }
    println!("{} {}", dim("pairing URI:"), uri);
    println!("\n{}", dim("The token is shown only now. Revoke it with `openshell remote revoke <device>`."));
    Ok(())
}

/// A QR code drawn with Unicode half blocks (two rows per line).
pub fn qr_text(data: &str) -> Option<String> {
    let code = qrcode::QrCode::new(data.as_bytes()).ok()?;
    Some(
        code.render::<qrcode::render::unicode::Dense1x2>()
            .dark_color(qrcode::render::unicode::Dense1x2::Light)
            .light_color(qrcode::render::unicode::Dense1x2::Dark)
            .quiet_zone(true)
            .build(),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn qr_code_renders() {
        let q = super::qr_text("openshell://pair?app=x&url=http%3A%2F%2F192.168.1.2%3A7420&token=osd_abc")
            .unwrap();
        assert!(q.lines().count() > 10);
        assert!(q.contains('█') || q.contains('▀') || q.contains('▄'));
    }
}
