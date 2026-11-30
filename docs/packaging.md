# Packaging

Firefox is built as the Alpine package **uflinux-webbrowser**, installed as a
generic "Web Browser": no vendor branding anywhere the user can see it.

## Layout

| path | contents |
|---|---|
| `aports/uflinux-webbrowser/` | the aport: `APKBUILD`, `mozconfig.in`, patches, prefs, policies, launcher, desktop file |
| `extensions/codec-filter/` | the VAAPI/V4L2 codec-filter WebExtension + native host |
| `config/` | `arches.json` (per-arch flags) and `sources.lock.json` (every pinned download) |
| `profiles/` | committed PGO/BOLT profiles, one tarball per arch (placeholders until the first `refresh-profiles.yml` run) |
| `keys/` | the public half of the release signing key |
| `ci/` | builder `Containerfile`, container wrapper, phase runner |
| `scripts/` | fetch, build, sign, verify and matrix helpers |

## Packages produced

| package | contents |
|---|---|
| `uflinux-webbrowser` | the browser, the GNOME theme, `vendor-prefs.js`, `policies.json`, `distribution.ini`, the launcher and the desktop entry |
| `uflinux-webbrowser-ublock` | uBlock Origin, as an unpacked `distribution/extensions` entry (noarch) |
| `uflinux-webbrowser-codec-filter` | the codec-filter xpi, its native messaging host, and `uflinux-codec-probe` (arch-specific: the probe is compiled) |
| `uflinux-webbrowser-intl` | the locale packs, split out so a minimal install stays small |
| `uflinux-webbrowser-dbg` | debug symbols, split by abuild |

`uflinux-webbrowser` depends on the two extension subpackages, so installing
the browser installs the theme, the ad blocker and the codec filter together.
`apk add uflinux-webbrowser-ublock` is only interesting for someone rebuilding
the browser without it.

## Why a container

The build happens inside `ci/Containerfile`, an Alpine image carrying the exact
`makedepends` of the aport. Three reasons:

1. GitHub's Ubuntu runners cannot install Alpine packages, and the Firefox
   build needs Alpine's own Rust, LLVM and GTK versions -- not Ubuntu's.
2. `ppc64le` has no GitHub runner. The same image runs under qemu-user binfmt
   emulation on an x86_64 runner, so the toolchain is native for the target and
   only the CPU is emulated.
3. `abuild` refuses to run as root and wants a controlled `$SRCDEST`; the image
   sets both up once instead of in every job.

`ci/container.sh` is the single wrapper. It picks podman or docker, computes the
deterministic image tag (`uflinux-webbrowser-builder:<arch>-<Containerfile
sha256 prefix>`), builds the image if it is missing, and bind-mounts the repo at
`/work`, the distfile cache at `/distfiles` and the artifact directory at
`/artifacts`.

## Resumable builds

A build under qemu-user emulation (`ppc64le`, and `riscv64` if it were enabled)
does not fit GitHub's 6-hour job limit, so the build is split into phases and the
objdir is handed from one job to the next:

```
fetch -> unpack -> prepare -> build -> rootpkg
```

`unpack` is not optional: abuild's `default_prepare` only applies patches, it
does not extract anything, so a `prepare` without a preceding `unpack` fails with
"Is $builddir set correctly?". (`default_unpack` runs `default_fetch` itself, but
the pipeline still lists `fetch` first so the distfile cache is populated under
the right name.)

`ci/abuild-phase.sh` runs a subset of those phases, then writes a zstd tarball of
the objdir (`--preserve-permissions`, so the `pgo`/`bolt` state markers survive)
and a `phase-status` file. The next job restores the tarball and continues where
the previous one stopped. `scripts/ci-matrix.py` is the authority on how many
stages an arch needs:

```console
$ ./scripts/ci-matrix.py stages x86_64
1
```

A native arch needs one job. An emulated arch declares one stage per window it
needs (`ppc64le` declares 6), and `check-workflow` asserts that the workflow file
has one job per stage, so the matrix and the pipeline cannot drift apart silently.

## Dynamic linking

`mozconfig.in` turns on every `--with-system-*` Firefox 161 actually defines:
`av1 gbm jpeg libdrm libevent libvpx pipewire pixman png webp ffi icu nspr nss
zlib`. Anything else on such a list is a lie -- there is no
`--with-system-{opus,bz2,zstd,harfbuzz,freetype,graphite,dav1d,sqlite,vorbis,ogg}`
in this Firefox (options are declared with `option()`/`system_lib_option()` in
`*.configure` files; `toolkit/moz.configure` holds most of the system-library
ones), and `--enable-system-pixman` (which Alpine's own APKBUILD passes) is not
an option at all and is silently ignored. `--with-system-av1` is the one flag
with a real dependency chain: it pkg-configs for both `aom >= 3.0.0` and
`dav1d >= 1.2.1`, so both `-dev` packages are build dependencies. Opus is
vendored under `media/libopus` and always ends up inside libxul, which is why
Alpine's `opus-dev` is not in `makedepends`. GTK, Mesa, Wayland, PipeWire and
the Rust toolchain come from Alpine because they are `makedepends`, not because
of a configure flag.

`--enable-strip` is deliberately absent: Alpine strips and splits debug info
centrally. `options="!check"` is set because upstream's test suite is not
Alpine-aware.

`ffmpeg` is neither bundled nor linked: Firefox `dlopen`s the system library at
runtime, so `ffmpeg-libs` is a runtime dependency. That is what makes the codec
filter meaningful -- the decoder that plays a video is Alpine's, and Alpine's
ffmpeg is the one built against VAAPI.
