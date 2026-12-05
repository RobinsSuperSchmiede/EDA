# Remote access: use an app from other devices

An OpenShell app can be reached from your other devices over IP address and port – for example a
phone that hosts an app, its database and its API, and a laptop (or an AI agent on it) that uses
them. Everything is **off by default**; once on, the connection is **post-quantum secure by default**
(see [Post-quantum security](#post-quantum-security)).

```json
"runtime": {
  "remote": {
    "enabled": true,
    "bind": "0.0.0.0",
    "port": 7420,
    "allow": ["192.168.1.0/24", "100.64.0.0/10"],
    "shared_token": false,
    "rate_limit": { "requests_per_minute": 120, "max_failed_auth": 10, "block_minutes": 5 },
    "expose": [
      { "service": "frontend", "port": 8080 },
      { "service": "api", "port": 8081 },
      { "service": "postgres", "protocol": "tunnel" }
    ]
  }
}
```

## What other devices can reach

| Port | What | Login |
|---|---|---|
| `runtime.remote.port` (7420) | The **gateway**: `GET /v1/health` (public), `GET /v1/remote/info` and `POST /mcp/app` – the app's own functions over MCP, never developer tools, files, logs or the admin API – and `GET /v1/tunnel/<service>` | token (channel-bound) |
| `expose[]`, `protocol: tunnel` | Any TCP protocol (PostgreSQL, Redis, MQTT, a game server …) through the gateway's connection: `openshell remote tunnel <service>` on the other device | token (channel-bound) |
| `expose[].port`, `protocol: http` | A service's website or API, forwarded unchanged (WebSockets, streaming and uploads work) | token (default) or none |
| `expose[].port`, `protocol: tcp` | Any TCP protocol on its own port, unencrypted – only with `security: compatible` | address allowlist only |

The local control API (`127.0.0.1`, admin token) is never reachable from other devices.

## Security layers

| Layer | Setting | Notes |
|---|---|---|
| Off by default | `enabled` | Nothing listens until you switch it on |
| Bind address | `bind` | `0.0.0.0` = every network; a VPN address (`100.x.y.z` for Tailscale) = only your devices |
| Opt-in per service | `expose[]` | A service is reachable only if you list it, on the port you choose |
| Address allowlist | `allow`, `expose[].allow` | IPs or CIDR ranges; others are dropped right after the TCP handshake. Loopback is always allowed |
| Tokens | shared token, `openshell remote pair <device>` | Per-device tokens are stored as SHA-256 hashes, revocable one by one; `shared_token: false` accepts only them |
| Rate limit | `rate_limit.requests_per_minute` | Per address: requests on the gateway, new connections on exposed ports |
| Lockout | `rate_limit.max_failed_auth`, `block_minutes` | Too many wrong tokens block the address for a while; `openshell remote unblock <ip>` lifts it |
| Post-quantum TLS | `security` (default `post-quantum`) | TLS 1.3, hybrid `X25519MLKEM768` key exchange, 256-bit ciphers, for the gateway and exposed HTTP ports. Self-signed (fingerprint pinning) or your own certificate |
| Channel-bound login | `security: post-quantum` | Clients prove the token without sending it; the gateway proves it back – see below |
| Browser protection | – | The gateway rejects requests with an `Origin` header, so websites cannot call it |
| Audit | audit log, channel `remote` | Function calls with the device name, logins, failed logins, blocks, connections to exposed ports |

## Pair a device

```bash
openshell remote pair laptop
```

prints the device's token (only once), the MCP endpoint, the TLS fingerprint, a link per exposed
HTTP service and a QR code with a pairing URI:

```
openshell://pair?app=Notes&url=https%3A%2F%2F192.168.1.20%3A7420&token=osd_…&fp=AB%3ACD%3A…
```

Use the token as `Authorization: Bearer <token>` (MCP clients, scripts) or open
`https://192.168.1.20:8080/?openshell_token=<token>` once in a browser: OpenShell sets an
`HttpOnly`, `SameSite=Strict` cookie and reloads the page without the token in the address bar.

```bash
openshell remote devices          # paired devices, last use
openshell remote revoke laptop    # the laptop's token stops working immediately
openshell remote                  # everything at a glance
```

On the other device, `openshell remote connect` is the MCP server for local agents (Claude Code, Cursor, …):
it speaks post-quantum TLS with the pinned certificate and channel-bound login, so the token never leaves the
device. Put the pairing URI into a file (`pair.txt`, readable only by you) or `OPENSHELL_REMOTE`:

```json
{ "command": "openshell", "args": ["remote", "connect", "--pairing", "@/home/me/.config/notes-pair.txt"] }
```

```bash
openshell remote check --pairing @pair.txt               # key exchange, cipher, both sides authenticated
openshell remote tunnel postgres --pairing @pair.txt --port 5433   # then: psql -h 127.0.0.1 -p 5433
```

With `security: compatible`, MCP clients may also connect directly:
`{ "url": "https://192.168.1.20:7420/mcp/app", "headers": { "Authorization": "Bearer osd_…" } }`.

## Post-quantum security

A future quantum computer breaks the elliptic-curve cryptography of today's TLS: recorded traffic could be
decrypted later ("harvest now, decrypt later") and certificate signatures forged. With `security: post-quantum`
(the default) the gateway protects against both:

| Threat | Protection |
|---|---|
| Recorded traffic decrypted later | Only TLS 1.3 with the hybrid key exchange `X25519MLKEM768` (X25519 + ML-KEM-768, NIST FIPS 203) – the group current browsers, OpenSSL 3.5 and Go use. Classical key exchanges and TLS 1.2 are refused. The secret stays safe as long as either X25519 or ML-KEM holds |
| Symmetric encryption weakened (Grover) | Only AES-256-GCM and ChaCha20-Poly1305 (256-bit keys) |
| Forged certificate signature (man in the middle) | Channel-bound login: the client sends `Authorization: OpenShell-Channel <proof>`, an HMAC-SHA-256 over keying material exported from *this* TLS connection, keyed with the SHA-256 of its token; the gateway answers with its own proof (`x-openshell-channel-proof`). Someone in the middle has two different TLS connections and can neither produce nor relay a proof. `openshell remote connect`/`tunnel` refuse any answer without a valid proof |
| Token stolen in transit | The token is never sent; tokens have 256 bits of entropy |
| Bundles and updates tampered with | Hybrid ML-DSA-65 + Ed25519 signatures ([distribution.md](distribution.md)) |

The post-quantum algorithms come from [libcrux](https://github.com/cryspen/libcrux) (formally verified); the
implementation was tested against OpenSSL 3.5 in both directions. Exposed HTTP ports for browsers use the same
post-quantum TLS but authenticate the server with its certificate (browsers do not pin); for full protection of
raw protocols use `tunnel`. `security: compatible` restores the classical behaviour (bearer tokens, TLS
optional, `tcp` exposure) for clients that cannot do any of this.

## TLS

TLS is on by default (`security: post-quantum`). It uses a self-signed certificate created once
(`.openshell/data/remote-cert.pem`, `remote-key.pem`) for `localhost`, the device's addresses and
reuses it. Browsers warn about self-signed certificates; compare the fingerprint that
`openshell remote` shows with the one the browser displays, or use your own certificate:

```json
"tls": { "cert": "certs/fullchain.pem", "key": "certs/privkey.pem" }
```

With Tailscale, `tailscale cert <name>.ts.net` gives a trusted certificate for the device.

## Typical setups

| Goal | Configuration |
|---|---|
| Phone hosts an app, laptop at home uses it | `bind: "0.0.0.0"`, `allow: ["192.168.1.0/24"]`, pair the laptop, `openshell remote connect` on it |
| Reachable only through a VPN | `bind: "100.x.y.z"` (the phone's Tailscale address), `shared_token: false` |
| Database on the phone for a desktop tool | `expose: [{ "service": "postgres", "protocol": "tunnel" }]`, `openshell remote tunnel postgres` on the desktop |
| A website for the family in the LAN | `expose: [{ "service": "frontend", "port": 8080 }]`, open the link from `openshell remote pair <device>` |

Never expose a port to the internet without TLS and an allowlist; prefer a VPN.

## Limits

- Exposed HTTP ports check the token on the **first request of a connection**; later requests on the
  same keep-alive connection are trusted. After revoking a device, its open connections end when the
  client closes them (restart the app to cut them immediately).
- `tcp` ports have no login and no encryption – prefer `tunnel`; otherwise use `allow`, a VPN, or the
  service's own authentication.
- Rate limits and blocks are kept in memory and reset when the app restarts.
- The tokens give access to the app profile and exposed services only. Give a device its own scopes
  with `openshell remote pair <device> --scopes read` (default: what the app grants agents); scopes limit
  the app's functions, not exposed services. The gateway's MCP endpoint needs `agents.enabled: true`.
