//! Post-quantum cryptography.
//!
//! Everything that crosses the network or has to stay trustworthy for years uses a hybrid of a
//! classical algorithm and a NIST post-quantum standard, so it stays secure as long as *either*
//! holds:
//!
//! * **Key exchange (TLS)** – `X25519MLKEM768` (X25519 + ML-KEM-768, FIPS 203; IETF
//!   `draft-ietf-tls-ecdhe-mlkem`, code point `0x11EC`, the group browsers and OpenSSL 3.5 use).
//!   Recorded traffic cannot be decrypted later by a quantum computer ("harvest now, decrypt
//!   later"). Only TLS 1.3 with 256-bit ciphers (AES-256-GCM, ChaCha20-Poly1305) is offered,
//!   which keeps 128-bit security against Grover's algorithm.
//! * **Authentication** – TLS certificates are still classical (ECDSA), and a quantum computer
//!   could forge their signatures during a handshake. So clients and the gateway also prove to
//!   each other that they hold the pairing secret, with HMAC-SHA-256 over keying material
//!   exported from *this* TLS connection (RFC 5705 / 8446 §7.5). A man in the middle has two
//!   different TLS connections and cannot produce or relay either proof; HMAC with a 256-bit
//!   key is not weakened by known quantum algorithms. The token itself never crosses the wire.
//! * **Signatures** (app bundles, updates) – ML-DSA-65 (FIPS 204) *and* Ed25519; both must
//!   verify.
//!
//! The post-quantum primitives come from libcrux (formally verified, pure Rust), the classical
//! ones from ring – no C toolchain beyond what ring needs, so Android builds stay simple.

use anyhow::{anyhow, bail, Context, Result};
use libcrux_ml_kem::mlkem768;
use ring::rand::SecureRandom;
use rustls::crypto::{
    ActiveKeyExchange, CompletedKeyExchange, CryptoProvider, SharedSecret, SupportedKxGroup,
};
use rustls::{NamedGroup, PeerMisbehaved, ProtocolVersion};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// `len` bytes from the operating system's CSPRNG.
pub fn random_bytes(len: usize) -> Vec<u8> {
    let mut b = vec![0u8; len];
    ring::rand::SystemRandom::new().fill(&mut b).expect("the operating system's random generator failed");
    b
}

fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    ring::rand::SystemRandom::new().fill(&mut b).expect("the operating system's random generator failed");
    b
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

/// A new secret token: 256 bits from the OS (64 hex characters), with an optional prefix.
pub fn new_token(prefix: &str) -> String {
    format!("{prefix}{}", hex(&random::<32>()))
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let d = ring::digest::digest(&ring::digest::SHA256, data);
    d.as_ref().try_into().expect("SHA-256 is 32 bytes")
}

// ---------------------------------------------------------------------------------------------
// X25519MLKEM768
// ---------------------------------------------------------------------------------------------

const MLKEM768_EK: usize = 1184;
const MLKEM768_CT: usize = 1088;
const X25519_LEN: usize = 32;

/// The hybrid key exchange group `X25519MLKEM768` for rustls.
///
/// Layout (ML-KEM first): client share `ek ‖ x25519`, server share `ct ‖ x25519`, shared
/// secret `ss_mlkem ‖ ss_x25519`.
#[derive(Debug)]
pub struct X25519MlKem768;

pub static X25519MLKEM768: &dyn SupportedKxGroup = &X25519MlKem768;

fn invalid_share() -> rustls::Error {
    rustls::Error::PeerMisbehaved(PeerMisbehaved::InvalidKeyShare)
}

impl SupportedKxGroup for X25519MlKem768 {
    fn start(&self) -> Result<Box<dyn ActiveKeyExchange>, rustls::Error> {
        let classical = rustls::crypto::ring::kx_group::X25519.start()?;
        let pair = mlkem768::generate_key_pair(random::<64>());
        let mut pub_key = Vec::with_capacity(MLKEM768_EK + X25519_LEN);
        pub_key.extend_from_slice(pair.public_key().as_slice());
        pub_key.extend_from_slice(classical.pub_key());
        Ok(Box::new(ActiveHybrid { classical, pair, pub_key }))
    }

    /// Server side: encapsulate to the client's ML-KEM key and complete X25519.
    fn start_and_complete(&self, client_share: &[u8]) -> Result<CompletedKeyExchange, rustls::Error> {
        if client_share.len() != MLKEM768_EK + X25519_LEN {
            return Err(invalid_share());
        }
        let (ek, x) = client_share.split_at(MLKEM768_EK);
        let ek = mlkem768::MlKem768PublicKey::try_from(ek).map_err(|_| invalid_share())?;
        if !mlkem768::validate_public_key(&ek) {
            return Err(invalid_share());
        }
        let classical = rustls::crypto::ring::kx_group::X25519.start_and_complete(x)?;
        let (ct, ss) = mlkem768::encapsulate(&ek, random::<32>());
        let mut pub_key = Vec::with_capacity(MLKEM768_CT + X25519_LEN);
        pub_key.extend_from_slice(ct.as_slice());
        pub_key.extend_from_slice(&classical.pub_key);
        let mut secret = Vec::with_capacity(64);
        secret.extend_from_slice(&ss);
        secret.extend_from_slice(classical.secret.secret_bytes());
        Ok(CompletedKeyExchange { group: self.name(), pub_key, secret: SharedSecret::from(secret) })
    }

    fn ffdhe_group(&self) -> Option<rustls::ffdhe_groups::FfdheGroup<'static>> {
        None
    }

    fn name(&self) -> NamedGroup {
        NamedGroup::X25519MLKEM768
    }

    fn usable_for_version(&self, version: ProtocolVersion) -> bool {
        version == ProtocolVersion::TLSv1_3
    }
}

struct ActiveHybrid {
    classical: Box<dyn ActiveKeyExchange>,
    pair: mlkem768::MlKem768KeyPair,
    pub_key: Vec<u8>,
}

impl ActiveKeyExchange for ActiveHybrid {
    /// Client side: decapsulate the server's ciphertext and complete X25519.
    fn complete(self: Box<Self>, server_share: &[u8]) -> Result<SharedSecret, rustls::Error> {
        if server_share.len() != MLKEM768_CT + X25519_LEN {
            return Err(invalid_share());
        }
        let (ct, x) = server_share.split_at(MLKEM768_CT);
        let ct = mlkem768::MlKem768Ciphertext::try_from(ct).map_err(|_| invalid_share())?;
        let ss = mlkem768::decapsulate(self.pair.private_key(), &ct);
        let classical = self.classical.complete(x)?;
        let mut secret = Vec::with_capacity(64);
        secret.extend_from_slice(&ss);
        secret.extend_from_slice(classical.secret_bytes());
        Ok(SharedSecret::from(secret))
    }

    /// Lets a client that also offers plain X25519 reuse this share (compatible mode).
    fn hybrid_component(&self) -> Option<(NamedGroup, &[u8])> {
        Some((self.classical.group(), self.classical.pub_key()))
    }

    fn complete_hybrid_component(self: Box<Self>, peer: &[u8]) -> Result<SharedSecret, rustls::Error> {
        self.classical.complete(peer)
    }

    fn pub_key(&self) -> &[u8] {
        &self.pub_key
    }

    fn ffdhe_group(&self) -> Option<rustls::ffdhe_groups::FfdheGroup<'static>> {
        None
    }

    fn group(&self) -> NamedGroup {
        NamedGroup::X25519MLKEM768
    }
}

/// TLS crypto: TLS 1.3 cipher suites with 256-bit keys and `X25519MLKEM768`. With
/// `post_quantum_only` no classical key exchange is offered or accepted at all; otherwise
/// X25519 and P-256 follow as fallbacks for clients without ML-KEM.
pub fn tls_provider(post_quantum_only: bool) -> CryptoProvider {
    use rustls::crypto::ring::{cipher_suite, default_provider, kx_group};
    let mut kx_groups = vec![X25519MLKEM768];
    if !post_quantum_only {
        kx_groups.extend([kx_group::X25519, kx_group::SECP256R1]);
    }
    CryptoProvider {
        cipher_suites: vec![
            cipher_suite::TLS13_AES_256_GCM_SHA384,
            cipher_suite::TLS13_CHACHA20_POLY1305_SHA256,
        ],
        kx_groups,
        ..default_provider()
    }
}

pub static TLS13_ONLY: &[&rustls::SupportedProtocolVersion] = &[&rustls::version::TLS13];

/// Name of the negotiated key exchange group, e.g. `X25519MLKEM768`.
pub fn group_name(g: NamedGroup) -> String {
    match g {
        NamedGroup::X25519MLKEM768 => "X25519MLKEM768".into(),
        other => format!("{other:?}"),
    }
}

// ---------------------------------------------------------------------------------------------
// Channel-bound authentication
// ---------------------------------------------------------------------------------------------

/// Exporter label for the channel proofs (RFC 8446 §7.5).
pub const EXPORTER_LABEL: &[u8] = b"EXPORTER-openshell-channel-v1";
/// `Authorization: OpenShell-Channel <proof>` – the client's proof.
pub const AUTH_SCHEME: &str = "OpenShell-Channel";
/// The gateway's proof in every authenticated response.
pub const SERVER_PROOF_HEADER: &str = "x-openshell-channel-proof";

/// The key both sides use for channel proofs: SHA-256 of the token (the gateway stores only
/// this hash for device tokens).
pub fn channel_key(token: &str) -> [u8; 32] {
    sha256(token.trim().as_bytes())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Client,
    Server,
}

/// HMAC-SHA-256(key, role ‖ exporter) as hex.
pub fn channel_proof(key: &[u8; 32], exporter: &[u8], role: Role) -> String {
    let k = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, key);
    let mut ctx = ring::hmac::Context::with_key(&k);
    ctx.update(match role {
        Role::Client => b"openshell channel v1 client\0",
        Role::Server => b"openshell channel v1 server\0",
    });
    ctx.update(exporter);
    hex(ctx.sign().as_ref())
}

/// Constant-time check of a channel proof.
pub fn verify_channel_proof(key: &[u8; 32], exporter: &[u8], role: Role, proof: &str) -> bool {
    let Some(given) = unhex(proof) else { return false };
    let k = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, key);
    let mut msg = Vec::with_capacity(32 + exporter.len());
    msg.extend_from_slice(match role {
        Role::Client => b"openshell channel v1 client\0",
        Role::Server => b"openshell channel v1 server\0",
    });
    msg.extend_from_slice(exporter);
    ring::hmac::verify(&k, &msg, &given).is_ok()
}

// ---------------------------------------------------------------------------------------------
// Hybrid signatures: ML-DSA-65 + Ed25519
// ---------------------------------------------------------------------------------------------

/// Domain separation for signatures (ML-DSA context string).
const SIGN_CONTEXT: &[u8] = b"openshell-sign-v1";

/// A hybrid public key, serialised as `osk1:<ed25519 hex>:<ml-dsa-65 hex>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicKey {
    pub ed25519: Vec<u8>,
    pub mldsa: Vec<u8>,
}

impl PublicKey {
    pub fn parse(s: &str) -> Result<Self> {
        let mut parts = s.trim().split(':');
        if parts.next() != Some("osk1") {
            bail!("not an OpenShell public key (expected `osk1:…`)");
        }
        let ed = parts.next().and_then(unhex).filter(|b| b.len() == 32);
        let ml = parts
            .next()
            .and_then(unhex)
            .filter(|b| b.len() == libcrux_ml_dsa::ml_dsa_65::MLDSA65VerificationKey::len());
        match (ed, ml, parts.next()) {
            (Some(ed25519), Some(mldsa), None) => Ok(Self { ed25519, mldsa }),
            _ => bail!("malformed OpenShell public key"),
        }
    }

    /// Short identifier: first 16 hex characters of SHA-256 over the encoded key.
    pub fn id(&self) -> String {
        hex(&sha256(self.to_string().as_bytes())[..8])
    }

    pub fn verify(&self, message: &[u8], sig: &Signature) -> Result<()> {
        ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, &self.ed25519)
            .verify(message, &sig.ed25519)
            .map_err(|_| anyhow!("Ed25519 signature is invalid"))?;
        let vk: [u8; libcrux_ml_dsa::ml_dsa_65::MLDSA65VerificationKey::len()] =
            self.mldsa.as_slice().try_into().map_err(|_| anyhow!("bad ML-DSA key"))?;
        let s: [u8; libcrux_ml_dsa::ml_dsa_65::MLDSA65Signature::len()] =
            sig.mldsa.as_slice().try_into().map_err(|_| anyhow!("ML-DSA signature has the wrong length"))?;
        libcrux_ml_dsa::ml_dsa_65::verify(
            &libcrux_ml_dsa::ml_dsa_65::MLDSA65VerificationKey::new(vk),
            message,
            SIGN_CONTEXT,
            &libcrux_ml_dsa::ml_dsa_65::MLDSA65Signature::new(s),
        )
        .map_err(|_| anyhow!("ML-DSA-65 signature is invalid"))
    }
}

impl std::fmt::Display for PublicKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "osk1:{}:{}", hex(&self.ed25519), hex(&self.mldsa))
    }
}

/// A hybrid signature (both parts must verify).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signature {
    #[serde(with = "hex_bytes")]
    pub ed25519: Vec<u8>,
    #[serde(with = "hex_bytes")]
    pub mldsa: Vec<u8>,
}

mod hex_bytes {
    use serde::{Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(b: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&super::hex(b))
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let s = String::deserialize(d)?;
        super::unhex(&s).ok_or_else(|| serde::de::Error::custom("invalid hex"))
    }
}

/// A hybrid signing key. Stored as the two 32-byte seeds (`osk1-secret:<ed seed>:<ml seed>`);
/// the key pairs are derived from them deterministically.
pub struct SigningKey {
    ed_seed: [u8; 32],
    ml_seed: [u8; 32],
}

impl SigningKey {
    pub fn generate() -> Self {
        Self { ed_seed: random(), ml_seed: random() }
    }

    fn ed(&self) -> ring::signature::Ed25519KeyPair {
        ring::signature::Ed25519KeyPair::from_seed_unchecked(&self.ed_seed).expect("valid Ed25519 seed")
    }

    fn ml(&self) -> libcrux_ml_dsa::ml_dsa_65::MLDSA65KeyPair {
        libcrux_ml_dsa::ml_dsa_65::generate_key_pair(self.ml_seed)
    }

    pub fn public_key(&self) -> PublicKey {
        use ring::signature::KeyPair;
        PublicKey {
            ed25519: self.ed().public_key().as_ref().to_vec(),
            mldsa: self.ml().verification_key.as_ref().to_vec(),
        }
    }

    pub fn sign(&self, message: &[u8]) -> Result<Signature> {
        let ed25519 = self.ed().sign(message).as_ref().to_vec();
        let ml = self.ml();
        let s = libcrux_ml_dsa::ml_dsa_65::sign(&ml.signing_key, message, SIGN_CONTEXT, random())
            .map_err(|e| anyhow!("ML-DSA signing failed: {e:?}"))?;
        Ok(Signature { ed25519, mldsa: s.as_ref().to_vec() })
    }

    pub fn encode(&self) -> String {
        format!("osk1-secret:{}:{}", hex(&self.ed_seed), hex(&self.ml_seed))
    }

    pub fn decode(s: &str) -> Result<Self> {
        let mut parts = s.trim().split(':');
        if parts.next() != Some("osk1-secret") {
            bail!("not an OpenShell signing key");
        }
        let seed = |p: Option<&str>| -> Option<[u8; 32]> { p.and_then(unhex)?.try_into().ok() };
        match (seed(parts.next()), seed(parts.next())) {
            (Some(ed_seed), Some(ml_seed)) => Ok(Self { ed_seed, ml_seed }),
            _ => bail!("malformed OpenShell signing key"),
        }
    }

    pub fn load(path: &Path) -> Result<Self> {
        let s = std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
        Self::decode(&s)
    }

    /// Write the key, readable only by the user on Unix.
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, self.encode() + "\n")
            .with_context(|| format!("cannot write {}", path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hybrid_key_exchange_agrees() {
        let client = X25519MLKEM768.start().unwrap();
        assert_eq!(client.pub_key().len(), MLKEM768_EK + X25519_LEN);
        let server = X25519MLKEM768.start_and_complete(client.pub_key()).unwrap();
        assert_eq!(server.pub_key.len(), MLKEM768_CT + X25519_LEN);
        let client_secret = client.complete(&server.pub_key).unwrap();
        assert_eq!(client_secret.secret_bytes(), server.secret.secret_bytes());
        assert_eq!(client_secret.secret_bytes().len(), 64);
    }

    #[test]
    fn malformed_shares_are_rejected() {
        assert!(X25519MLKEM768.start_and_complete(&[0u8; 32]).is_err());
        let client = X25519MLKEM768.start().unwrap();
        assert!(client.complete(&[0u8; 100]).is_err());
    }

    #[test]
    fn tampered_ciphertext_gives_a_different_secret() {
        let client = X25519MLKEM768.start().unwrap();
        let server = X25519MLKEM768.start_and_complete(client.pub_key()).unwrap();
        let mut ct = server.pub_key.clone();
        ct[10] ^= 1;
        // ML-KEM uses implicit rejection: no error, but the secrets differ
        let secret = client.complete(&ct).unwrap();
        assert_ne!(secret.secret_bytes(), server.secret.secret_bytes());
    }

    #[test]
    fn channel_proofs_are_bound_to_key_channel_and_role() {
        let key = channel_key("osd_secret");
        let exporter = [7u8; 32];
        let p = channel_proof(&key, &exporter, Role::Client);
        assert!(verify_channel_proof(&key, &exporter, Role::Client, &p));
        assert!(!verify_channel_proof(&key, &exporter, Role::Server, &p), "roles differ");
        assert!(!verify_channel_proof(&key, &[8u8; 32], Role::Client, &p), "channels differ");
        assert!(!verify_channel_proof(&channel_key("other"), &exporter, Role::Client, &p));
        assert!(!verify_channel_proof(&key, &exporter, Role::Client, "zz"));
    }

    #[test]
    fn hybrid_signatures() {
        let key = SigningKey::generate();
        let public = key.public_key();
        let sig = key.sign(b"bundle digest").unwrap();
        public.verify(b"bundle digest", &sig).unwrap();
        assert!(public.verify(b"other", &sig).is_err());
        // both halves are required
        let mut broken = sig.clone();
        broken.mldsa[0] ^= 1;
        assert!(public.verify(b"bundle digest", &broken).is_err());
        let mut broken = sig;
        broken.ed25519[0] ^= 1;
        assert!(public.verify(b"bundle digest", &broken).is_err());
        // round trips
        assert_eq!(PublicKey::parse(&public.to_string()).unwrap(), public);
        let again = SigningKey::decode(&key.encode()).unwrap();
        assert_eq!(again.public_key(), public);
        assert_eq!(public.id().len(), 16);
    }

    #[test]
    fn tokens_have_256_bits() {
        let t = new_token("osd_");
        assert_eq!(t.len(), 4 + 64);
        assert_ne!(t, new_token("osd_"));
    }
}
