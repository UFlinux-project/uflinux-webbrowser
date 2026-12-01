# Signing

Every release asset is signed with an **EC P-384** key, and the key is verified
in two independent places, because the two signatures answer two different
questions.

## 1. The in-package signature — "may `apk add` install this?"

Alpine's apk v2 format carries signature streams *inside* the gzip container,
and `apk add` refuses a package whose control archive is not signed by a key in
`/etc/apk/keys`. apk v2 names its stream types `RSA` and `RSA256`, but the
payload is whatever `openssl dgst -sign` produced, so — exactly as UFLinux's own
builder does — we carry an **EC P-384 signature inside the `RSA256` stream**:
`abuild-sign` writes a DER ECDSA signature there, and `apk verify` checks it
against the `.pub` key. Verified against apk-tools 3.0.9.

Two details of the format matter, and both were learned the hard way:

- The digest covers the **compressed control stream, byte for byte** — the exact
  bytes that sit between the signature stream and the data payload. Anything
  that recompresses the control archive after signing invalidates the signature.
  `scripts/apk-control.py` therefore splices streams verbatim and never
  round-trips them through gzip. The data payload is not signed directly; it is
  covered by the `datahash` line in `.PKGINFO`.
- `abuild rootpkg` always signs with the builder's own key first, so the release
  signature *replaces* that stream rather than adding a second one. A client
  reports a package `UNTRUSTED` if any signature in it uses a key it does not
  know, and no UFLinux client will trust the builder's throwaway key.

Consequences for the pipeline:

- `PACKAGER_PRIVKEY` must be **unset** during `abuild rootpkg`, so that abuild
  signs with the throwaway key from the builder image rather than failing. The
  real signature is applied afterwards, by `scripts/sign-apk.sh sign`, in the
  `collect` job.
- `sign-apk.sh` passes the key to `abuild-sign` with `-k`/`-p`, **not** through
  `PACKAGER_PRIVKEY`: abuild sources `/etc/abuild.conf` and `~/.abuild/abuild.conf`
  before it reads the environment, so a `PACKAGER_PRIVKEY` in those files
  silently wins and the package comes back signed with the wrong key.
- `abuild-sign` derives the stream name from the *basename* of the public key,
  so the key files must be named `uflinux-webbrowser.ec384` and
  `uflinux-webbrowser.ec384.pub`. The public half is committed at
  [keys/uflinux-webbrowser.ec384.pub](../keys/uflinux-webbrowser.ec384.pub).

## 2. The detached signature — "did I download the bytes the release produced?"

Each `.apk.zst` gets a `.sig`: `openssl dgst -sha384 -sign` over the compressed
asset. Anyone can check a download with no apk tooling at all, and this is the
signature that protects against a truncated or substituted asset — the
in-package signature cannot, since it lives inside the file being checked.

`SHA256SUMS` ships alongside for convenience, but the `.sig` is the authoritative
one; the sums file is itself covered by the release tag.

## Verifying

```console
$ apk add ./uflinux-webbrowser-153.8.0-r0.apk   # after installing the pubkey
$ openssl dgst -sha384 -verify keys/uflinux-webbrowser.ec384.pub \
    -signature uflinux-webbrowser-153.8.0-r0.apk.zst.sig \
    uflinux-webbrowser-153.8.0-r0.apk.zst
Verified OK
```

To make `apk` trust the key system-wide, drop the public key into
`/etc/apk/keys/uflinux-webbrowser.ec384.pub`. Locally, `sign-apk.sh verify` does
the same check with `apk verify --keys-dir $KEYS_DIR`.

## The key

| | |
|---|---|
| curve | NIST P-384 (`secp384r1`) |
| public half | committed at `keys/uflinux-webbrowser.ec384.pub` |
| private half | GitHub Actions secret `UFLINUX_APK_SIGNING_KEY` (PEM text) |
| offline copy | out-of-band; the repository cannot regenerate it |

`scripts/sign-apk.sh` accepts the key either as PEM text in
`UFLINUX_APK_SIGNING_KEY` (written to a `0600` temp file removed on exit) or as
a path in `UFLINUX_APK_SIGNING_KEY_FILE`. `UFLINUX_APK_PUBKEY` overrides the
public key path, which is how a test key is used without touching the committed
one.

`scripts/sign-apk.sh keygen` creates a fresh keypair for development. It prints
the paths and refuses to overwrite an existing key, so a throwaway key cannot
quietly replace the release key.

## Rotating the key

1. Generate the new pair with `sign-apk.sh keygen`.
2. Add the new `.pub` to the distro's `apk/keys` directory and ship it in an
   updated `uflinux-repo` package — old and new keys coexist in
   `/etc/apk/keys`, so nothing breaks during the transition.
3. Update the `UFLINUX_APK_SIGNING_KEY` secret and replace
   `keys/uflinux-webbrowser.ec384.pub`.
4. Re-sign any still-supported apk with the new key; previously signed apks stay
   verifiable as long as the old public key remains installed.
