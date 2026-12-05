# Distribution: signed bundles, feeds and updates

A portable app bundle (`.osapp`, `openshell package --target bundle`) runs unchanged on every OpenShell host. This
page covers how to publish bundles, how other devices install them, and how installed apps update themselves –
without trusting the network in between.

## Keys and signatures

```bash
openshell keys generate        # ~/.openshell/keys/signing.key, prints the public key osk1:…
openshell keys show            # the public key again
```

Signatures are **hybrid and post-quantum**: ML-DSA-65 (NIST FIPS 204) *and* Ed25519; a bundle is accepted only if
both verify. They cover the bundle's identifier, version, SHA-256 and size. `openshell package --target bundle`
and `openshell push` sign automatically when a key is available (`OPENSHELL_SIGNING_KEY` – the key itself or
`@path` – for CI, else `~/.openshell/keys/signing.key`); `openshell sign <file.osapp>` signs an existing bundle.
The signature is stored next to the bundle as `<file>.osapp.sig` and embedded in `downloads.json`.

Keep the signing key secret and backed up: installed apps only accept updates signed with a key they trust.

## Feeds: publish with `openshell push`

A feed is a directory with bundles and a `downloads.json` – on a web server it is a download page and an update
feed at the same time.

```bash
openshell push /srv/www/notes                           # build, sign and copy into a directory
openshell push https://files.example.com/notes/ --header "Authorization: Bearer …"   # HTTP PUT
openshell push ./feed --bundle dist/notes-1.2.0.osapp   # an existing bundle
```

`push` merges the new bundle into the feed's `downloads.json` (other files of a release, such as installers from
`openshell release manifest`, stay listed).

## Install with `openshell pull`

```bash
openshell trust add osk1:… --name "Notes Inc."           # once per publisher
openshell pull https://files.example.com/notes/downloads.json
openshell pull https://files.example.com/notes/notes-1.2.0.osapp --start
openshell pull ./notes-1.2.0.osapp --trust osk1:…        # trust a key for this pull only
```

`pull` downloads into a content-addressed store (`~/.openshell/store/sha256/<hash>.osapp`), checks the SHA-256
announced by the feed, verifies the signature and that the key is trusted, and installs the bundle into
`~/.openshell/apps/<identifier>` (an existing version is replaced atomically; the app's data in `.openshell/` is
kept). Unsigned bundles are refused unless you pass `--allow-unsigned` (only for bundles you built yourself);
`openshell trust list` / `remove` manage trusted keys.

## Automatic updates

```json
"package": {
  "update_url": "https://files.example.com/notes/downloads.json",
  "trusted_keys": ["osk1:…"],
  "auto_update": "install"
}
```

| `auto_update` | Behaviour |
|---|---|
| `notify` (default) | `GET /v1/update` and `openshell update` report a newer version |
| `install` | A minute after start and then every six hours, an installed bundle checks the feed, downloads a newer bundle, verifies it against **its own** `trusted_keys` and keeps it; it is installed at the next start (no files change under a running app). The desktop shows a notification |
| `off` | No checks |

`openshell update --install` does the same on demand (immediately if the app is not running). A staged update is
verified again before it is installed; one that does not verify is discarded. `POST /v1/update/stage` triggers the
download through the control API.

Native installers (NSIS, MSI, DMG, …) are listed in the same feed; `openshell update` shows their download link.
