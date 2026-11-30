# UFLinux Web Browser

Firefox for [UFLinux](https://github.com/UFlinux-project/uflinux), packaged as a
generic **Web Browser** (`uflinux-webbrowser`, `provides=webbrowser`) rather
than as "Firefox": no Mozilla branding is redistributed, so the package owns the
name, the desktop entry, and the profile directory outright.

Upstream Firefox is patched rather than forked. Each release is built from the
official source tarball with a small patch series, a hardened mozconfig, a
committed preference file, and a Firefox policy file.

## What you get

- Latest stable Firefox, built against Alpine's system libraries wherever
  Firefox supports it.
- [firefox-gnome-theme](https://github.com/rafaelmardojai/firefox-gnome-theme)
  and [uBlock Origin](https://github.com/gorhill/uBlock) installed as
  system extensions, both as separate subpackages.
- LibreWolf-style privacy defaults: no telemetry, no Normandy, no studies, no
  Pocket, no Firefox Accounts/Sync, no container/virtual-domain identity
  separation, no DNS-over-HTTPS (the system resolver is used), no captive
  portal or geolocation probes, no Mozilla location service.
- `browser.tabs.unloadOnLowMemory` on, Picture-in-Picture off, HTTPS-Only
  Mode on, auto-Fill off, no built-in password manager.
- [`uflinux-codec-filter`](extensions/codec-filter/) — an h264ify-style
  extension that blocks the codecs the platform cannot decode in hardware
  (VAAPI / v4l2-m2m), so sites fall back to a playable stream instead of
  decoding in software or failing.
- Detached **EC P-384** signatures next to every `.apk`.

See [docs/prefs.md](docs/prefs.md) for the full preference and policy list, and
[docs/packaging.md](docs/packaging.md) for what is bundled versus linked.

## Layout

| Path | Contents |
| --- | --- |
| `aports/uflinux-webbrowser/` | the APKBUILD recipe, mozconfig template, patches, prefs, policies, desktop entry |
| `aports/uflinux-webbrowser/patches/` | the patch series |
| `extensions/codec-filter/` | the codec-filter WebExtension and its hardware probe |
| `config/` | architecture matrix and pinned source versions/checksums |
| `ci/` | builder container and the phase runner used by CI |
| `scripts/` | signing, profile packing, checksum and workflow validation |
| `profiles/` | committed PGO and BOLT profiles (placeholders until the first profile refresh) |
| `keys/` | the public half of the release signing key |
| `.github/workflows/` | the build pipeline |

## Building

The build runs in a container so that the toolchain (Clang, ThinLTO, PGO, BOLT)
matches between a local machine and CI. `podman` or `docker` is required.

```sh
# Build the builder image for one architecture
./ci/container.sh build x86_64

# Run one abuild phase inside it (fetch, unpack, prepare, build, rootpkg)
./ci/container.sh run x86_64 env=PHASE_ARGS='-d -F -s /distfiles' -- \
    /work/ci/abuild-phase.sh fetch unpack prepare build rootpkg
```

The repository is mounted at `/work`, `distfiles/` at `/distfiles`, and
`artifacts/` at `/artifacts`. Finished `.apk` files are collected into
`artifacts/apks.tar`.

abuild has no `install` phase: `build` compiles and installs into `$pkgdir`,
`rootpkg` re-runs packaging as root and writes the `.apk` files. A long build is
split across CI jobs by re-running `build` with the object directory restored
from the previous job's stage tarball — see [docs/ci.md](docs/ci.md).

`PACKAGER_PRIVKEY` must stay unset during the build: abuild signs with the
throwaway key from the builder image, and the EC P-384 release signature is
applied afterwards by `scripts/sign-apk.sh` — see
[docs/signing.md](docs/signing.md).

To turn the packages from `artifacts/in` into signed, compressed release
assets, run `UFLINUX_APK_SIGNING_KEY_FILE=... ./ci/collect.sh`. It does the
same audit, signing and `zstd` compression as the `collect` CI job, inside the
builder image, and writes the results to `artifacts/out`.

## Checks

```sh
python3 scripts/ci-matrix.py check
python3 scripts/ci-matrix.py check-workflow .github/workflows/build.yml
./scripts/check-apkbuild-sums.sh
./scripts/verify-package.sh
shellcheck ci/*.sh scripts/*.sh
```

## Releases

Releases publish one `.apk` per architecture plus `.apk.zst`, a
`.apk.zst.sig` EC P-384 signature, and `SHA256SUMS`. The verification key is
[`keys/uflinux-webbrowser.ec384.pub`](keys/uflinux-webbrowser.ec384.pub);
see [docs/signing.md](docs/signing.md).

Before the first release, run `refresh-profiles.yml` once and merge its PR: the
archives in `profiles/` are placeholders, so until then a release build is
ThinLTO-only (no PGO, no BOLT) rather than failing.

## Supported architectures

x86_64 and aarch64 are native GitHub runners and get the full treatment:
Clang + ThinLTO, PGO, and BOLT. ppc64le and riscv64 are cross-compiled under
QEMU, which is why the pipeline is split into resumable phases. Both are
currently disabled, so a release ships x86_64 and aarch64 — see
[docs/ci.md](docs/ci.md).
