# UFLinux Web Browser

Firefox for [UFLinux](https://github.com/UFlinux-project/uflinux), packaged as a
generic **Web Browser** (`uflinux-webbrowser`, `provides=webbrowser`) rather
than as "Firefox": no Mozilla branding is redistributed, so the package owns the
name, the desktop entry, and the profile directory outright.

Upstream Firefox is patched rather than forked. Each release is built from the
official source tarball with a small patch series, a hardened mozconfig, a
committed preference file, and a Firefox policy file.

## What you get

- Firefox ESR pinned by `config/sources.lock.json`, built against Alpine's system libraries wherever
  Firefox supports it.
- The launcher seeds [firefox-gnome-theme](https://github.com/rafaelmardojai/firefox-gnome-theme)
  into the browser profile. [uBlock Origin](https://github.com/gorhill/uBlock)
  is installed as a system extension from the required `-ublock` subpackage.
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
| `keys/` | the public half of the release signing key |
| `.github/workflows/` | the build pipeline |

## Building

The build runs in a container so that the toolchain (Clang, ThinLTO, PGO, BOLT)
matches between a local machine and CI. `podman` or `docker` is required.

```sh
# Build the builder image for one architecture
./ci/container.sh build x86_64

# Run one abuild phase inside it (fetch, unpack, prepare, build, rootpkg)
./ci/container.sh run x86_64 --env PHASE_ARGS='-d -F -s /distfiles' \
    --env APKS_OUTPUT=/artifacts/apks.tar -- \
    /work/ci/abuild-phase.sh fetch unpack prepare build rootpkg
```

The repository is mounted at `/work`, `distfiles/` at `/distfiles`, and
`artifacts/` at `/artifacts`. Finished `.apk` files are collected into
`artifacts/apks.tar`.

The build compiles Firefox, and `rootpkg` assembles the APKs. CI can resume
compilation from a checkpoint and runs package and smoke-test jobs separately.
See [CI and releases](docs/ci.md).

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
python3 scripts/ci-matrix.py matrix --public
./scripts/check-apkbuild-sums.sh
./scripts/verify-package.sh
shellcheck ci/*.sh scripts/*.sh
```

## Releases

Releases publish compressed APKs, detached EC P-384 signatures, and
`SHA256SUMS`. The verification key is
[`keys/uflinux-webbrowser.ec384.pub`](keys/uflinux-webbrowser.ec384.pub);
see [docs/signing.md](docs/signing.md).

Public version tags require packages for x86_64, aarch64, ppc64le, and riscv64. The
release workflow trains and applies PGO where `config/arches.json` asks for it; BOLT
is a separate step on top of that, configured per architecture and currently off. The
PPC64 package targets POWER8, and the RISC-V package targets RV64GC. See
[CI and releases](docs/ci.md) for the architecture and test matrix.
