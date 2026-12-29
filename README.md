# UFLinux Web Browser

The native browser is a Rust application for GNOME 51, GTK 4.24 and libadwaita 1.10. Chromium Embedded Framework (CEF) handles web content, JavaScript and media. The window uses AdwTabView, AdwTabBar, AdwTabOverview and a responsive header bar. The start page and new tabs are native, with a centered search field and up to ten bookmarks. Google is the default search engine. Existing preferences are preserved. Normal and private start pages leave libcef unloaded until the first web navigation.

**Testing on Alpine** — Select **Complete build → Run workflow → preview** for x86_64 and aarch64. The browser and codec probe compile against a pinned stock CEF 160 SDK. The APK includes its own glibc runtime. The [build guide](ci/cef/README.md) covers testing and protected signing. POWER and RISC-V can stay on the signed Firefox release during this transition.

## Open a window

```sh
webbrowser https://uflinux.org/
webbrowser --new-window
webbrowser --private-window https://example.org/
webbrowser --webview https://example.org/help
```

A URL launch presents the actual window with the requested tabs before starting CEF. The first GTK frame is followed by asynchronous codec detection, library loading and database maintenance. CEF initialization stays on the GTK thread. Closing, stopping or replacing a pending navigation cancels the old request. Start pages load their shortcuts in the background.

Ctrl+L focuses the address bar. Ctrl+T and Ctrl+W create and close tabs. Use Ctrl+D or **Bookmark Page** in the main menu to toggle a bookmark. Ctrl+H and Ctrl+J open history and downloads. Ctrl+Shift+N opens a private window. F11 toggles fullscreen. Use Ctrl+Tab and Ctrl+Shift+Tab to switch tabs, or Ctrl+Page Down and Ctrl+Page Up. Middle-click or Ctrl-click a link to open a background tab. Links opened by a site can retain their opener and form submission.

Ctrl+F opens a floating search field with the current match and total. Press Enter, Ctrl+G or F3 for the next match. Hold Shift with any of them to go back. Escape closes the field and returns focus to the page. The panel moves when it covers a match.

The main menu has a zoom control. Use **−** and **+** to change the page scale or click the percentage to reset it. Ctrl+−, Ctrl++ and Ctrl+0 provide the same actions. The address bar shows **Reload** or **Stop Loading** at its right edge. **Preferences → Appearance → Show Reload in Toolbar** moves that control next to the navigation buttons. Ctrl+R and F5 reload the page.

Open **Preferences** with Ctrl+, and use Ctrl+F there to search. **Appearance** controls vertical tabs and hover previews. F9 toggles the tab sidebar, which overlays the page in narrow windows. Hover and overview previews stay in memory, including in private windows. Their resolution follows the display scale up to 300%. When you switch tabs, the selected page’s preview fills the view until Chromium supplies a new frame.

Downloads go to the desktop’s XDG Downloads folder. Change the folder or enable **Ask Where to Save** in **Preferences → General**. Existing files are preserved when names collide. The toolbar button shows aggregate progress, including indeterminate and paused transfers. It opens a popover with six recent transfers and hides ten seconds after completion. Unread failures stay visible. **Show All Downloads** and Ctrl+J open the manager. Search by filename or site and filter by status. Active transfers appear first, with controls to pause, resume or cancel. Select a completed file to open it or click the folder icon to reveal it. Each row’s menu offers available actions such as copying the download address and removing a history entry. The header menu lets you pause all, resume all or clear completed downloads.

Closing a tab keeps its active transfers alive. Closing the last relevant window asks before cancelling them. Normal downloads retain their metadata in SQLite. An interrupted download can be retried from the beginning after a restart if Chromium confirmed a reusable HTTP(S) GET. The manager omits retry URLs containing credentials or query strings, as well as POST, blob and data URLs. Start those transfers again from their original page. Pause and resume apply to live transfers only. Private transfers stay in memory, and clearing history leaves downloaded files in place.

Click the connection icon in the address bar to inspect the site origin, connection status, negotiated protocol and certificate when available. **View Certificate** shows the subject, issuer, validity, serial number and SHA-256 fingerprints for the certificate and reported issuer chain.

Use **Install as Web App** to add the current HTTP or HTTPS site to the desktop. Each launcher passes an opaque ID to `webbrowser --app ID`. The user-visible name and URL never enter the command line. Each app has a persistent CEF request context under `$XDG_DATA_HOME/uflinux-webbrowser/cef/app-ID`. Preferences can remove a launcher. Removing one preserves its site data.

Other applications can request a minimal window through the session bus. The method takes one HTTP or HTTPS URL and returns when the window opens. It provides no access to the page DOM or cookies.

```sh
gdbus call --session --dest org.uflinux.WebBrowser \
  --object-path /org/uflinux/WebBrowser/WebView \
  --method org.uflinux.WebBrowser1.OpenWebView https://example.org/help
```

Each webview and private window uses an independent in-memory context. These windows omit visits and downloads from the browser database. Files saved to disk remain there. Installed apps do not contribute to browser history either.

## Data and upgrades

The browser stores preferences, bookmarks, downloads, history and launcher IDs in SQLite. CEF owns site data in a separate directory. No Firefox cookies, passwords or preferences are imported.

The preview leaves the old Firefox profiles available for rollback. On first use the full source build removes seeded, unlocked profiles directly under the old browser-specific roots `~/.mozilla-webbrowser` and `$XDG_CONFIG_HOME/webbrowser`. A profile must have the old theme marker and launcher-generated stylesheet header. The old launcher also shared `~/.mozilla/firefox` with Firefox. Preferences offers separate destructive confirmation for recognized profiles there. Custom profile paths, symlinked profiles and profiles with lock files are skipped.

## Build the Rust application

Use Rust 2024, Clang and LLVM 23, LLD, GLib 2.90, GTK 4.24, libadwaita 1.10, GDK Wayland, gettext, SQLite, libva, libdrm and Vulkan development headers. The [Alpine recipe](aports/uflinux-webbrowser/APKBUILD) installs the browser, native probe, CEF runtime, icons, gettext catalogs, desktop file and D-Bus service. The existing `webbrowser.desktop` ID keeps UFLinux's taskbar pins and MIME defaults working.

For a development CEF 160 SDK compatible with your system libc, set `CEF_ROOT` to the directory containing `include/capi` and `Release/libcef.so`. At runtime `UFLINUX_CEF_RESOURCES` selects the directory containing libcef.so and its supporting files. The installed default is `/usr/lib/uflinux-webbrowser`. Keep the snapshot, PAKs, locales and any ICU data beside libcef. The application rejects a mismatched CEF API hash. Full source builds use the musl SDK. Preview builds use the private runtime described above.

```sh
export CEF_ROOT=/absolute/path/to/sdk
export CC=clang-23 CXX=clang++-23
export RUSTFLAGS="-Clinker=clang-23 -Clink-arg=-fuse-ld=lld"
export LD_LIBRARY_PATH="$CEF_ROOT/Release"
export UFLINUX_CEF_RESOURCES="$CEF_ROOT/Release"
cargo build --locked --release
make -C extensions/codec-filter/host CC="$CC" LDFLAGS=-fuse-ld=lld
cp extensions/codec-filter/host/uflinux-codec-probe target/release/
make -C po install DESTDIR="$PWD/target/stage"
export UFLINUX_WEBBROWSER_LOCALEDIR="$PWD/target/stage/usr/share/locale"
target/release/webbrowser
```

## Source builds and release checks

Run **Complete build** from GitHub Actions for one architecture or all four. Push and pull request builds only run the fast tests. The [build guide](ci/cef/README.md) explains the job sequence, cache keys, diagnostics and how to resume a run.

| Target | Standard hosted runner | Optimizations and checks |
| --- | --- | --- |
| x86_64 | ubuntu-26.04 | Native PGO and BOLT for libcef and the Rust application, installed desktop and pacing tests |
| aarch64 | ubuntu-26.04-arm | Native PGO and BOLT for both components, installed desktop and pacing tests |
| ppc64le | ubuntu-26.04 | Cross-build for POWER8 ELFv2, target package and dependency checks |
| riscv64 | ubuntu-26.04 | Cross-build for RV64GC LP64D, target package and dependency checks |

All four builds use LLVM 23 distributed ThinLTO for the final Chromium/CEF library and enable VA-API and V4L2. The Rust release profile uses optimization level 3, fat LTO and one codegen unit. The scripts pin Chromium 160.0.8195.19, CEF branch 8195, Crubit and the Alpine Chromium recipe. The browser builds against the headers from the same SDK that the package ships.

CI verifies each APKv3 candidate using a disposable key. Before promotion, verify a supported Chromium revision and test the installed browser, hardware playback and frame synchronization on the target hardware. VA-API requires a compatible device, driver and codec. The protected signing job produces native APK signatures and detached signatures. In the apps repository, `python3 scripts/webbrowser-release.py update --release TAG --native-pair` upgrades x86_64 and aarch64 and preserves the Firefox packages for ppc64le and riscv64. Omit `--native-pair` for a complete four-target release.

## Rendering and memory

CEF uses windowless Alloy views. GTK owns the Wayland surface. GTK, Mesa and the compositor manage presentation, synchronization and commit timing. For DMA-BUF views Chromium schedules frames on its own compositor clock at the browser’s requested rate. This keeps video production running when GTK ticks arrive late or irregularly. Other views use the GTK frame clock to request frames, refine fractional refresh intervals with completed GDK timings, coalesce early ticks and skip missed deadlines. Switching displays or changing scale and fullscreen state resets timing history. The fallback rate is 60 FPS.

The [UFLinux CEF patch](patches/cef-uflinux-pacing.patch) exposes frame demand from Chromium for pages and popups. Hidden or suspended views release displayed frames and stop ticking. With GTK scheduling on a stock SDK, visible idle pages receive a probe every 100 ms to resume delayed animations. Chromium scheduling needs no such probe. The source build lets GTK sleep while Chromium’s GLib source is inactive. The stock CEF 160 preview backs off by 1 ms after repeated empty polls and by up to 40 ms after an extended quiet period with zero CEF views. Ready file descriptors still wake it immediately.

The [deferred paint patch](patches/cef-4358-deferred-paint.patch) comes from [CEF change 4358](https://github.com/chromiumembedded/cef/pull/4358). The Rust renderer checks each DMA-BUF layout and validates the displayed region before importing a GDK texture. It retains the frame until GTK releases the texture and the buffer's implicit fences signal. The producer holds at most four frames per page or popup. On import failure the patched runtime switches capture to BGRA without reloading the document or disabling GPU support for other tabs.

On compatible Wayland systems, stock CEF 160 lends the browser a DMA-BUF only during its accelerated paint callback. GTK’s GPU renderer copies the frame into a separate texture at backing resolution before CEF can recycle the source. With a website open, **Preferences → Hardware Acceleration → Current Display → Frame Transport** shows `DMA-BUF → GSK` for this path. This read-only status reflects the active tab. The native start page has no Chromium frames to report. This avoids the full-page CPU readback during video playback. During a resize, the browser keeps the last complete frame until Chromium produces a frame that fits the viewport.

Other displays and software rendering use BGRA memory textures. When stock CEF cannot deliver or import a frame, new views on the affected output temporarily use BGRA. The browser retries acceleration on new views after five seconds or a change in display or format feedback. Reload the affected page to recreate its view using software transfer. The browser never automatically replays the navigation. Set `UFLINUX_WEBBROWSER_DMABUF=0` before launch to compare with BGRA while leaving hardware video decoding enabled.

**Preferences → Hardware Acceleration** shows the current display scale and refresh rate, frame transport and target rate, GPU, renderer and Chromium feature status. WebGPU interoperability follows Chromium’s automatic hardware and driver checks. The separate WebGPU adapter query can fail even if the feature is enabled. These diagnostics use an isolated Chromium graphics page only after the engine has started. The active tab’s media observer runs while this category is visible. It reports the decoder, dimensions, codec and HDR transfer function when Chromium supplies them. The playback row counts dropped frames from the active top-level document’s playing video elements. This can miss embedded players. Window presentation is a separate measurement using completed GDK timings, with discarded presentations per sample. Missing timings are shown as a dash.

The [HDR capture patch](patches/cef-uflinux-hdr.patch) requests 16-bit floating-point RGBA from Chromium’s compositor and video capturer. On GNOME Wayland, the browser checks the current monitor’s active HDR mode via Mutter DisplayConfig and requires GDK support for ABGR16161616F. It tags the imported DMA-BUF as linear sRGB and leaves final display mapping to the compositor. Moving between monitors or changing the desktop color mode triggers a recheck. An unavailable display service, disabled setting or stock SDK keeps SDR output. Capture startup and import failures fall back to software paint. The browser reports HDR output only after importing a linear frame. This source-build path still requires validation with the patched SDK on an HDR desktop.

The native C probe checks VA-API and V4L2 M2M devices. Navigation shares one in-flight request, validates cached capabilities against the helper’s device fingerprint and uses the default codec policy on failure or a two-second timeout. The optional Vulkan Video probe lists advertised decode profiles on demand. Check the current video decoder to see whether Chromium is using a device for playback.

**Preferences → Video Playback** offers adaptive, strict and unrestricted preferences with per-origin overrides for new tabs. The [Chromium patch](patches/chromium-uflinux-media.patch) calls Rust through the versioned C function `uflinux_media_v1` in the renderer. It checks document media queries, MediaSource, Media Capabilities and WebRTC capabilities and local SDP. Each document is identified by its CEF frame token. Unknown formats, workers without a window and key-system queries keep Chromium’s answers. The policy can narrow support, never add it. The stock CEF preview uses Chromium’s codec choices and disables these controls. No JavaScript codec shim is installed.

Adaptive mode can relax recently denied families within the tab’s renderer for the affected origin after a decode or unsupported-source error, or 12 seconds without progress in a visible, playing video with data available. It can request one reload for a visible top-level page without POST data per live view. Strict mode keeps the restrictions. The codec preference does not force the hardware decoder.

### Ad blocking

**Preferences → Ad Blocking** controls filtering for regular browsing, private windows and installed web apps. Minimal WebViews are excluded. Reload a page to apply changed rules to its existing content. The current website switch covers the exact hostname, including embedded resources on that page. Exceptions added in a private window expire with that window. Other list and rule settings are shared.

The Rust [adblock](https://crates.io/crates/adblock) engine checks CEF subresource requests. It keeps main navigations and downloads available. The optional CSS installer uses a fixed script to attach a constructed stylesheet. It accepts hiding selectors and never executes subscription scriptlets. The request counter is held in memory and resets on navigation.

With EasyList enabled, a streaming Rust filter also hides client-side ad placement keys in YouTube watch pages, embeds and player API responses. It keeps the original response length and leaves media streams untouched. The master switch, website exceptions and WebView exclusion apply here too. This does not remove advertising stitched into the video itself. The counter measures blocked network requests only.

[EasyList and EasyPrivacy](crates/browser-adblock/lists/NOTICE) are bundled and enabled by default. Choose Czech and Slovak, German or French regional lists, add trusted HTTPS subscriptions, or enter one custom network or hiding rule per line. For example, `||ads.example.org^$script` blocks scripts from that host and `example.org##.sponsored` hides matching elements. Use **Save Rules** after editing.

After the first protected navigation the browser checks enabled lists every four days. Turn off **Update Automatically** to use **Update Now** exclusively. Updates use the system curl client with HTTPS-only redirects, a 30-second timeout and a 16 MiB limit per list. A failed transfer preserves the last usable copy and retries after an hour when automatic checks are enabled. The browser rebuilds the compiled cache on a worker and swaps engines without restarting CEF.

Wheel ticks use Chromium’s scroll animation. Touchpads retain fractional pixel deltas. When GTK combines two samples roughly one refresh apart, the browser sends the first immediately and schedules the second within one frame. New input or lifting your fingers flushes any pending movement. A flick uses Chromium’s native momentum when desktop animations are enabled. Touching the pad again, clicking, typing or leaving the tab cancels inertia.

During scrolling, if two accelerated frames arrive before GTK draws the page, the browser can hold one extra texture and show the two most recent frames in order. A queued predecessor expires after one refresh interval and is discarded on direction reversal. Low-memory mode, active video, the external frame scheduler and software rendering bypass this queue. Software rendering reuses one spare pixel buffer per visible frame widget after GTK releases it. Small updates copy the combined damage since the buffer’s last paint. Large changes, size changes and gaps in damage history require a full copy.

The low-memory setting defaults on at 2 GiB or below, including cgroup v2 memory limits. It requests a renderer process limit of three and a 64 MiB disk cache. Interaction raises the page cap from 30 FPS to the monitor’s refresh rate for 750 ms after the last input. Low-memory and software views temporarily step down to 60 or 30 FPS when repeated transfers exceed the frame budget. They retry the full rate after two seconds. Active video follows the display’s refresh rate even in low-memory mode. This setting takes effect on restart and reduces the preview bounds from 400 × 250 to 224 × 140 logical pixels. Chromium can exceed the requested process count. **Unload Background Tabs** frees inactive web views after confirmation. Selecting an unloaded tab reloads its URL.

**Preferences → Performance → Inactive Tabs** unloads background web tabs after ten minutes by default. Change the timeout, disable suspension or enter comma-separated domains to keep open, including their subdomains. This is independent of the low-memory setting. Applications and webviews are excluded. The browser checks background tabs every ten seconds. It keeps pinned, loading, downloading and playing tabs open and requires an idle response from every frame. Input changes, active calls, media capture, pending requests and running audio contexts can prevent unloading. The check is conservative, but cannot detect every kind of application state. Add exceptions for sites with important in-memory work.

The preview cache is shared across windows. Its estimated pixel budget is 48 MiB, or 12 MiB in low-memory mode. At most two background captures run at once. On memory pressure, the browser drops background previews first. Under critical pressure it may unload one eligible tab at a time after a minute of inactivity, oldest first. All suspension protections, the off switch and site exceptions still apply.

An unloaded tab keeps its URL history and scroll coordinates in memory. Its preview can be evicted. Selecting it creates another browser view, reloads the URL and attempts to restore the position. It cannot restore arbitrary JavaScript state. Automatic suspension skips histories with POST data or failed navigation.

### Performance measurements

Set `UFLINUX_WEBBROWSER_STARTUP_STATS=1` to log monotonic timestamps in microseconds on stderr. The markers include the first GTK paint, input dispatch, CEF initialization, first visible web view paint callback and library row paints. They omit URLs and key values. The [Wayland performance harness](ci/cef/perf/README.md) measures command launch to compositor presentation independently of these application events.

### Frame diagnostics

Start a fresh process with `UFLINUX_WEBBROWSER_FRAME_STATS=1` to print the scheduler, texture backend, target rate, presentation FPS, frame intervals (p50, p95 and p99) discarded frames, bytes copied by the software path and frame transfer time on stderr. These are top-level GTK surface presentations, which can include toolbar animations. Reports require presentation feedback and exclude idle gaps above 200 ms. Set `UFLINUX_WEBBROWSER_FRAME_PACING=gtk` to force GTK scheduling or `UFLINUX_WEBBROWSER_FRAME_PACING=internal` to force Chromium scheduling. Neither variable changes saved preferences.

For a reproducible workload, close any running instance of the test browser and run the following command. The local page scrolls for 4.5 seconds. Reload to repeat. Discard startup and resize samples.

```sh
UFLINUX_WEBBROWSER_FRAME_STATS=1 target/release/webbrowser "file://$PWD/ci/cef/scroll.html"
```

The first wheel or touchpad movement switches the benchmark to manual mode. For comparisons, let the automatic run finish in each browser, scroll steadily for several seconds, then pause. The page reports the rate and 95th percentile interval of DOM scroll updates. Check presentation timings separately. Compare the wheel and touchpad in separate runs, including a flick followed by a tap to stop it.

Compare five runs on each scheduler at 60, 120 and 144 Hz, including 4K fullscreen at 150% scaling. Include a physical variable-refresh display. A virtual display can mask irregular GTK ticks. With controls hidden, compare changes in dropped and total video frames over the same playback interval at a fixed resolution and codec. Repeat with `UFLINUX_WEBBROWSER_FRAME_STATS=0` to check performance without diagnostic ticks. Record median throughput, long frame intervals, input-to-presentation delay, CPU usage and process-tree PSS. Check real VRR and mixed-monitor transitions separately from virtual display results.

## Tests and translations

```sh
cargo fmt --all --check
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
make -C po pot check
dbus-run-session -- xvfb-run -a bash ci/cef/smoke.sh target/release/webbrowser
```

The desktop test uses a temporary home and a loopback server. It verifies that the native start page has no libcef mapping, then exercises WebAssembly, WebM playback, the absence of page-level codec shims, media support queries, network and cosmetic filters, website exceptions, navigation, typing, zoom, find across the page, bookmarking, foreground and background links, scripted popups, XDG download paths and collisions, privacy, the webview interface and two persistent app profiles on the same origin. It reports process-tree proportional set size (PSS), including how many processes were unreadable. Run on a low-memory x86_64 VM and repeat on real VA-API and V4L2 targets.

On a Wayland display with DMA-BUF support, run `cargo test -p browser-renderer --test dmabuf -- --ignored`. Set `DRM_RENDER_NODE` to override `/dev/dri/renderD128`. This test imports a real GBM allocation into GDK, checks the copied pixels after overwriting the source and verifies the producer stays alive through the last reference in the deferred path. Check actual decoder selection separately.

Run `cargo run --locked -p browser-engine --example smoke -- --pacing` to verify that an idle page resumes animation, renders the expected pixels, releases its texture on hide and repaints on remap. On compatible hardware, replace `--pacing` with `--dmabuf` to exercise CEF accelerated paint before and after remapping. The latter fails if capture falls back to BGRA.

For an additional FP16 import test, run the DMA-BUF test again with `UFLINUX_TEST_HDR=1`. It reads back a red channel above SDR white from a real GBM allocation.

Build the engine example and run the playback harness with the SDK’s resources available. It generates silent VP9 test patterns locally, plays each for ten seconds both windowed and fullscreen and prints the video frame counts and GTK presentation measurements. Use a display of at least 60 Hz. The SDR tests require 1920 × 1080 (`sdr`) or 3840 × 2160 (`sdr4k`), at least 590 frames and at most 1% dropped frames. The HDR test uses 3840 × 2160 VP9 Profile 2 with BT.2020/PQ metadata and additionally requires a high dynamic range media query and FP16 DMA-BUF output.

```sh
cargo build --locked --release -p browser-engine --example smoke
ci/cef/video.sh target/release/examples/smoke sdr
ci/cef/video.sh target/release/examples/smoke sdr4k
ci/cef/video.sh target/release/examples/smoke hdr
```

For final HDR verification enable HDR in GNOME on a compatible display, then check a YouTube 2160p60 HDR stream in a window and fullscreen. Verify the selected quality and BT.2020 color in Stats for nerds. In Hardware Acceleration check the active decoder, PQ or HLG signal and FP16 transport. Record dropped frames over the same interval in each mode. Verify visible highlight detail with a reference pattern and confirm that moving to an SDR output returns to SDR.

To check display scaling with the development SDK, run the following in a Wayland session at 125%, 150% and 200%. The smoke test compares the actual CEF texture size with the GTK view size multiplied by the surface scale, rounding up to whole pixels.

```sh
cargo run --locked -p browser-engine --example smoke -- 'data:text/html,<title>PASS</title>'
```

Also move a working tab between displays at 125% and 150%. At default page zoom, `window.devicePixelRatio` should follow the new scale even when both displays have the same integer GTK scale factor.

Translations use the `uflinux-webbrowser` gettext domain and the shared GNOME language list. See [po](po/README.md).
