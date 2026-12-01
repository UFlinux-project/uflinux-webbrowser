# Packaging

Firefox is built as the Alpine package **uflinux-webbrowser**, installed as a
generic "Web Browser": no vendor branding anywhere the user can see it.

## Why ESR

The base is the Extended Support Release, currently 153.8.0, and not the newest
release. This was decided by being wrong first: 161.0 was built and shipped, and
the desktop it produced looked broken in four unrelated ways, three of which were
the *version*, not the packaging.

Everything this package adds on top of upstream is written against a particular
Firefox: the theme's selectors are markup, `policies.json` is a schema,
`vendor-prefs.js` is a list of names, and the codec filter's `world: "MAIN"` is an
API version. On the fast train all four move every four weeks, and nothing in a
build detects the drift — a preference name that stopped existing is not an error,
it is a silent default that no longer says what it said, and a CSS rule whose
element was deleted is a rule that matches nothing. An ESR major keeps its markup,
its policy schema and its preference names for about a year, which turns every one
of those files from a race into a statement that stays true.

Two costs, both accepted:

* **The version goes down.** 153.8.0 sorts below the 161.0 released from this
  repository, so an installed 161.0 sees the ESR as a downgrade and `apk add`
  wants `--allow-downgrades` (or a remove and re-add). A monotonic version and an
  ESR base cannot both be kept without inventing a version scheme the index would
  not sort sanely, and the browser being correct matters more than the version
  going up.
* **Security fixes arrive as point releases.** 153.8.0 → 153.9.0 rather than the
  newest major. `refresh-sources.yml` watches `FIREFOX_ESR` (not
  `LATEST_FIREFOX_VERSION`) and opens the bump; the same ESR base means the patch
  series and the prefs almost always still apply, which is the point.

The theme is pinned to an upstream *commit* chosen to match the ESR major, not to
a tag: see the `$comment` on that entry in `config/sources.lock.json`.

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
| `uflinux-webbrowser-ublock` | uBlock Origin, as an application-scoped xpi in `browser/extensions` (noarch) |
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

`mozconfig.in` turns on every `--with-system-*` Firefox 153.8.0 ESR actually defines:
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

## The launcher and the theme

Firefox reads `userChrome.css` and `userContent.css` from the profile and from
nowhere else, so a theme that ships in `/usr/share` reaches the browser only if
something writes an `@import` into `<profile>/chrome/` first. That is the
launcher's one job, and it is the reason `/usr/bin/webbrowser` rather than the
appdir binary is the entry point.

Which profile that is, is the build's decision: `--with-user-appdir=webbrowser`
renames only the root a *dedicated* profile uses, so a plain launch shares
`~/.mozilla/firefox` with any other Firefox. The launcher reads that root, plus
`~/.mozilla-webbrowser` and `$XDG_CONFIG_HOME/webbrowser` for the layouts that do
use them, and resolves the default profile out of `profiles.ini` in all three of
the formats that file has ever had: the `[Install…] Default=<path>` pointer of
today's files, `Default=<N>` naming a section in yesterday's, and `Default=1`
inside the section itself before that.

On a first launch there is no `profiles.ini` yet, and the profile the browser
would create has a random prefix in its name that nobody can predict before it
starts. So the launcher writes a registry with a fixed profile name and points the
browser at it with `--profile`; the theme is in place for the first window rather
than the second. Once the browser has written its own `[Install…]` pointer the
launcher stops pinning and follows that pointer, which is also how a profile the
user picks later gets the theme.

`--no-theme` skips all of it and creates nothing, `--reset-theme` overwrites a
seed the user has edited, and `MOZ_FIREFOX_PROFILE` names a profile to seed by
path. None of this needs a browser to test: `scripts/test-launcher.sh` runs the
packaged launcher against a stub binary and a set of synthetic homes, and
`scripts/verify-package.sh` runs it on every built apk.

The theme itself is [firefox-gnome-theme](https://github.com/rafaelmardojai/firefox-gnome-theme),
pinned to a commit rather than a tag, and to an *older* commit than the newest
one: its majors track Firefox majors, and the releases after the one matching ESR
153 delete the rules for markup 156/157 removed, which on this browser is an
unstyled urlbar — a transparent search field, not a missing colour. The pinned
commit is the newest theme state written against 153-era UI;
`config/sources.lock.json` carries the reasoning and the date. The seed is an
`@import`, which costs nothing when a stylesheet stops matching, so the browser
starts unstyled rather than broken, and `userChrome.css` in the profile stays the
way to override it.

Two preferences decide whether chrome CSS is read and whether its icons can be
recoloured at all. They are set in `vendor-prefs.js`, not by the launcher: see the
comment in that file, and note that without
`svg.context-properties.content.enabled` a correctly installed theme shows black
icons on a dark desktop, which looks exactly like a broken theme.
