//! Client for a remote gateway (`openshell remote connect | tunnel | check`).
//!
//! * TLS 1.3 with `X25519MLKEM768` only (unless the gateway runs `security: compatible` and the
//!   user allows classical key exchange), certificate pinned by its SHA-256 fingerprint.
//! * Every request carries a channel proof instead of the token, and every authenticated
//!   response must carry the gateway's proof for the same connection – otherwise the client
//!   stops: someone without the secret answered (a man in the middle).
//! * Requests go over one HTTP/1.1 connection the client controls, so the proof is always bound
//!   to the connection the request travels on.

use super::devices::sha256_hex;
use super::tls::colon_hex;
use super::TUNNEL_PROTOCOL;
use crate::pq::{self, Role};
use anyhow::{anyhow, bail, Context, Result};
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::client::conn::http1::SendRequest;
use hyper::header::{self, HeaderMap, HeaderValue};
use hyper::{Method, Request, StatusCode};
use hyper_util::rt::TokioIo;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// Everything needed to reach a gateway, usually from a pairing URI
/// (`openshell://pair?app=…&url=…&token=…&fp=…&sec=pq`).
#[derive(Debug, Clone)]
pub struct Pairing {
    pub app: Option<String>,
    pub url: String,
    pub token: String,
    /// `AB:CD:…` SHA-256 fingerprint of the gateway's certificate.
    pub fingerprint: Option<String>,
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl Pairing {
    pub fn parse(uri: &str) -> Result<Self> {
        let rest = uri.trim().strip_prefix("openshell://pair?").ok_or_else(|| {
            anyhow!("not a pairing URI (expected `openshell://pair?…`, see `openshell remote pair`)")
        })?;
        let mut p = Pairing { app: None, url: String::new(), token: String::new(), fingerprint: None };
        for kv in rest.split('&') {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            let v = percent_decode(v);
            match k {
                "app" => p.app = Some(v),
                "url" => p.url = v,
                "token" => p.token = v,
                "fp" => p.fingerprint = Some(v),
                _ => {}
            }
        }
        if p.url.is_empty() || p.token.is_empty() {
            bail!("the pairing URI has no `url` or `token`");
        }
        Ok(p)
    }
}

/// Accepts exactly the certificate with the pinned fingerprint; handshake signatures are still
/// checked with it.
#[derive(Debug)]
pub(crate) struct Pinned {
    fingerprint: String,
    provider: Arc<CryptoProvider>,
}

impl Pinned {
    /// `fingerprint`: SHA-256 of the certificate as `AB:CD:…`.
    pub(crate) fn new(fingerprint: &str, provider: Arc<CryptoProvider>) -> Self {
        Self { fingerprint: fingerprint.to_uppercase(), provider }
    }
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if colon_hex(&sha256_hex(end_entity.as_ref())) == self.fingerprint {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(
                "the gateway's certificate does not match the pinned fingerprint".into(),
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

/// A gateway to connect to.
pub struct RemoteClient {
    pub pairing: Pairing,
    host: String,
    port: u16,
    /// `None`: plain HTTP (only with `allow_classical`).
    tls: Option<(Arc<rustls::ClientConfig>, ServerName<'static>)>,
    allow_classical: bool,
}

/// One authenticated HTTP/1.1 connection.
pub struct Connection {
    sender: SendRequest<Full<Bytes>>,
    exporter: Option<[u8; 32]>,
    key: [u8; 32],
    token: String,
    host_header: String,
    /// Negotiated key exchange group, e.g. `X25519MLKEM768`.
    pub key_exchange: Option<String>,
    pub cipher_suite: Option<String>,
}

pub struct Reply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl Reply {
    pub fn json(&self) -> Result<Value> {
        if self.body.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&self.body).context("the gateway sent invalid JSON")
    }
}

impl RemoteClient {
    /// `allow_classical`: accept gateways without the hybrid key exchange (and plain-HTTP
    /// gateways with bearer tokens) – only for gateways in `security: compatible`.
    pub fn new(pairing: Pairing, allow_classical: bool) -> Result<Self> {
        let url = reqwest::Url::parse(&pairing.url)
            .with_context(|| format!("invalid gateway URL `{}`", pairing.url))?;
        let host = url
            .host_str()
            .ok_or_else(|| anyhow!("the gateway URL has no host"))?
            .trim_matches(['[', ']'])
            .to_string();
        let port = url.port_or_known_default().unwrap_or(7420);
        let tls = match url.scheme() {
            "https" => {
                let fingerprint = pairing.fingerprint.clone().ok_or_else(|| {
                    anyhow!("an HTTPS gateway needs the certificate fingerprint (`fp=` in the pairing URI)")
                })?;
                let provider = Arc::new(pq::tls_provider(!allow_classical));
                let builder = rustls::ClientConfig::builder_with_provider(provider.clone());
                let builder = if allow_classical {
                    builder.with_safe_default_protocol_versions()?
                } else {
                    builder.with_protocol_versions(pq::TLS13_ONLY)?
                };
                let mut config = builder
                    .dangerous()
                    .with_custom_certificate_verifier(Arc::new(Pinned {
                        fingerprint: fingerprint.to_uppercase(),
                        provider,
                    }))
                    .with_no_client_auth();
                config.alpn_protocols = vec![b"http/1.1".to_vec()];
                let name = ServerName::try_from(host.clone()).context("invalid host name")?;
                Some((Arc::new(config), name))
            }
            "http" if allow_classical => None,
            "http" => bail!(
                "the gateway has no TLS, so the connection would be neither encrypted nor post-quantum; \
                 enable TLS on the host (default with `security: post-quantum`) or pass --compatible"
            ),
            other => bail!("unsupported scheme `{other}`"),
        };
        Ok(Self { pairing, host, port, tls, allow_classical })
    }

    /// Connect, handshake and authenticate both ways (`GET /v1/remote/info`).
    pub async fn open(&self) -> Result<(Connection, Value)> {
        let mut conn = self.connect().await?;
        let reply = conn.request(Method::GET, "/v1/remote/info", None, &[]).await?;
        if reply.status == StatusCode::UNAUTHORIZED {
            bail!("the gateway rejected the token: {}", error_text(&reply));
        }
        if !reply.status.is_success() {
            bail!("the gateway answered {}: {}", reply.status, error_text(&reply));
        }
        let info = reply.json()?;
        Ok((conn, info))
    }

    async fn connect(&self) -> Result<Connection> {
        let tcp = TcpStream::connect((self.host.as_str(), self.port))
            .await
            .with_context(|| format!("cannot reach the gateway at {}:{}", self.host, self.port))?;
        let _ = tcp.set_nodelay(true);
        let host_header = if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        };
        let token = self.pairing.token.trim().to_string();
        let key = pq::channel_key(&token);
        match &self.tls {
            Some((config, name)) => {
                let stream = tokio_rustls::TlsConnector::from(config.clone())
                    .connect(name.clone(), tcp)
                    .await
                    .context("TLS handshake with the gateway failed (post-quantum key exchange not supported, or a different certificate)")?;
                let c = stream.get_ref().1;
                let exporter = c
                    .export_keying_material([0u8; 32], pq::EXPORTER_LABEL, None)
                    .map_err(|e| anyhow!("cannot export keying material: {e}"))?;
                let key_exchange = c.negotiated_key_exchange_group().map(|g| pq::group_name(g.name()));
                let cipher_suite = c.negotiated_cipher_suite().map(|s| format!("{:?}", s.suite()));
                if !self.allow_classical && key_exchange.as_deref() != Some("X25519MLKEM768") {
                    bail!("the gateway did not use the post-quantum key exchange");
                }
                let (sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
                tokio::spawn(async move {
                    let _ = conn.with_upgrades().await;
                });
                Ok(Connection {
                    sender,
                    exporter: Some(exporter),
                    key,
                    token,
                    host_header,
                    key_exchange,
                    cipher_suite,
                })
            }
            None => {
                let (sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tcp)).await?;
                tokio::spawn(async move {
                    let _ = conn.with_upgrades().await;
                });
                Ok(Connection {
                    sender,
                    exporter: None,
                    key,
                    token,
                    host_header,
                    key_exchange: None,
                    cipher_suite: None,
                })
            }
        }
    }
}

fn error_text(r: &Reply) -> String {
    r.json()
        .ok()
        .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_string))
        .unwrap_or_else(|| String::from_utf8_lossy(&r.body).into_owned())
}

impl Connection {
    pub fn is_closed(&self) -> bool {
        self.sender.is_closed()
    }

    fn build(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        extra: &[(&str, &str)],
    ) -> Result<Request<Full<Bytes>>> {
        let auth = match &self.exporter {
            Some(exporter) => {
                format!("{} {}", pq::AUTH_SCHEME, pq::channel_proof(&self.key, exporter, Role::Client))
            }
            None => format!("Bearer {}", self.token),
        };
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, &self.host_header)
            .header(header::AUTHORIZATION, auth)
            .header(header::ACCEPT, "application/json, text/event-stream");
        for (k, v) in extra {
            req = req.header(*k, *v);
        }
        let body = match body {
            Some(v) => {
                req = req.header(header::CONTENT_TYPE, "application/json");
                Full::new(Bytes::from(serde_json::to_vec(v)?))
            }
            None => Full::new(Bytes::new()),
        };
        Ok(req.body(body)?)
    }

    /// The gateway must prove it holds the same secret, for this connection.
    fn check_server_proof(&self, status: StatusCode, headers: &HeaderMap) -> Result<()> {
        let Some(exporter) = &self.exporter else { return Ok(()) };
        if status == StatusCode::UNAUTHORIZED
            || status == StatusCode::FORBIDDEN
            || status == StatusCode::TOO_MANY_REQUESTS
        {
            return Ok(()); // refused: nothing was authenticated, nothing to prove
        }
        let proof = headers.get(pq::SERVER_PROOF_HEADER).and_then(|h| h.to_str().ok()).unwrap_or("");
        if !pq::verify_channel_proof(&self.key, exporter, Role::Server, proof) {
            bail!(
                "the gateway did not prove that it holds the pairing secret for this connection – \
                 possibly a man in the middle; disconnecting"
            );
        }
        Ok(())
    }

    pub async fn request(
        &mut self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        extra: &[(&str, &str)],
    ) -> Result<Reply> {
        let req = self.build(method, path, body, extra)?;
        self.sender.ready().await.context("the connection to the gateway closed")?;
        let resp = self.sender.send_request(req).await.context("request to the gateway failed")?;
        let status = resp.status();
        let headers = resp.headers().clone();
        let body =
            resp.into_body().collect().await.context("reading the gateway's answer failed")?.to_bytes();
        self.check_server_proof(status, &headers)?;
        Ok(Reply { status, headers, body })
    }

    /// Ask for a tunnel to `service`; afterwards the connection carries raw bytes.
    pub async fn upgrade(mut self, service: &str) -> Result<hyper::upgrade::Upgraded> {
        let path = format!("/v1/tunnel/{service}");
        let mut req = self.build(Method::GET, &path, None, &[])?;
        req.headers_mut().insert(header::CONNECTION, HeaderValue::from_static("upgrade"));
        req.headers_mut().insert(header::UPGRADE, HeaderValue::from_static(TUNNEL_PROTOCOL));
        self.sender.ready().await?;
        let resp = self.sender.send_request(req).await?;
        if resp.status() != StatusCode::SWITCHING_PROTOCOLS {
            let status = resp.status();
            let body = resp.into_body().collect().await.map(|b| b.to_bytes()).unwrap_or_default();
            let reply = Reply { status, headers: HeaderMap::new(), body };
            bail!("the gateway refused the tunnel ({status}): {}", error_text(&reply));
        }
        self.check_server_proof(resp.status(), resp.headers())?;
        Ok(hyper::upgrade::on(resp).await?)
    }
}

/// Connect and report what was negotiated (`openshell remote check`).
pub async fn check(client: &RemoteClient) -> Result<Value> {
    let (conn, info) = client.open().await?;
    Ok(json!({
        "url": client.pairing.url,
        "app": info.pointer("/app/name"),
        "key_exchange": conn.key_exchange,
        "cipher_suite": conn.cipher_suite,
        "post_quantum": conn.key_exchange.as_deref() == Some("X25519MLKEM768"),
        "channel_bound": conn.exporter.is_some(),
        "gateway_authenticated": conn.exporter.is_some(),
        "functions": info.get("functions"),
        "exposed": info.get("exposed"),
    }))
}

/// MCP over stdio, forwarded to the gateway's `/mcp/app` (`openshell remote connect`).
pub async fn serve_mcp(client: RemoteClient) -> Result<()> {
    let mut conn: Option<Connection> = None;
    let mut session: Option<String> = None;
    let mut stdin = BufReader::new(tokio::io::stdin()).lines();
    let mut stdout = tokio::io::stdout();
    while let Some(line) = stdin.next_line().await? {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                let err = json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":format!("parse error: {e}")}});
                write_line(&mut stdout, &err).await?;
                continue;
            }
        };
        let mut reply = None;
        for attempt in 0..2 {
            if conn.as_ref().is_none_or(|c| c.is_closed()) {
                match client.open().await {
                    Ok((c, _)) => conn = Some(c),
                    Err(e) => {
                        reply = Some(Err(e));
                        break;
                    }
                }
            }
            let c = conn.as_mut().expect("connected");
            let extra: Vec<(&str, &str)> =
                session.as_deref().map(|s| vec![("mcp-session-id", s)]).unwrap_or_default();
            match c.request(Method::POST, "/mcp/app", Some(&msg), &extra).await {
                Ok(r) => {
                    reply = Some(Ok(r));
                    break;
                }
                Err(e) if attempt == 0 && e.to_string().contains("man in the middle") => {
                    reply = Some(Err(e));
                    break;
                }
                Err(e) => {
                    conn = None;
                    reply = Some(Err(e));
                }
            }
        }
        match reply {
            Some(Ok(r)) => {
                if let Some(s) = r.headers.get("mcp-session-id").and_then(|h| h.to_str().ok()) {
                    session = Some(s.to_string());
                }
                if r.status.is_success() {
                    if !r.body.is_empty() {
                        write_line(&mut stdout, &r.json()?).await?;
                    }
                } else if let Some(id) = msg.get("id") {
                    let err = json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":format!("gateway: {} {}", r.status, error_text(&r))}});
                    write_line(&mut stdout, &err).await?;
                }
            }
            Some(Err(e)) => {
                eprintln!("openshell remote connect: {e:#}");
                if let Some(id) = msg.get("id") {
                    let err =
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":format!("{e:#}")}});
                    write_line(&mut stdout, &err).await?;
                }
            }
            None => {}
        }
    }
    Ok(())
}

async fn write_line(out: &mut tokio::io::Stdout, v: &Value) -> Result<()> {
    let mut s = serde_json::to_string(v)?;
    s.push('\n');
    out.write_all(s.as_bytes()).await?;
    out.flush().await?;
    Ok(())
}

/// Listen on `listen` and carry each connection through the gateway to `service`
/// (`openshell remote tunnel`). Returns the bound address via `ready` before serving.
pub async fn tunnel(
    client: Arc<RemoteClient>,
    service: String,
    listen: SocketAddr,
    ready: Option<tokio::sync::oneshot::Sender<SocketAddr>>,
) -> Result<()> {
    // fail early with a clear message (wrong token, not a tunnel, ...)
    let (_, info) = client.open().await?;
    let known = info
        .get("exposed")
        .and_then(|e| e.as_array())
        .is_some_and(|a| a.iter().any(|e| e["service"] == service.as_str() && e["protocol"] == "tunnel"));
    if !known {
        bail!("`{service}` is not exposed as a tunnel on this gateway (runtime.remote.expose with protocol `tunnel`)");
    }
    let listener = TcpListener::bind(listen).await.with_context(|| format!("cannot listen on {listen}"))?;
    let addr = listener.local_addr()?;
    if let Some(r) = ready {
        let _ = r.send(addr);
    }
    loop {
        let (mut local, _) = listener.accept().await?;
        let (client, service) = (client.clone(), service.clone());
        tokio::spawn(async move {
            let _ = local.set_nodelay(true);
            let result = async {
                let conn = client.connect().await?;
                let up = conn.upgrade(&service).await?;
                let mut up = TokioIo::new(up);
                tokio::io::copy_bidirectional(&mut local, &mut up).await?;
                anyhow::Ok(())
            }
            .await;
            if let Err(e) = result {
                eprintln!("openshell remote tunnel: {e:#}");
            }
        });
    }
}
