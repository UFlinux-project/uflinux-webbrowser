# Wayland browser performance checks

The [runner](run.sh) creates a disposable home, a private D-Bus session, a headless Mutter display and a loopback HTTP server. Input goes to the private compositor. Run from the browser checkout on Linux with Mutter, gdctl, dbus-run-session, gapplication, Python 3.10+ with PyGObject, and a working GTK and CEF runtime. Use absolute paths. Each executable needs its matching codec helper alongside it. Use builds compatible with the same SDK and profile schema.

```sh
export SDK="$PWD/.scratch/preview/lib"       # Directory containing libcef.so and its resources
export BROWSER="$PWD/target/release/webbrowser"
BASELINE="$SDK/webbrowser" bash ci/cef/perf/run.sh startup 20 > startup.jsonl
python3 ci/cef/perf/summary.py < startup.jsonl
bash ci/cef/perf/run.sh interactions
bash ci/cef/perf/run.sh pressure
bash ci/cef/perf/run.sh library 100000 1000
bash ci/cef/perf/run.sh scroll 5 default bgra
TEST_LOW=1 RATE=120 bash ci/cef/perf/run.sh scroll 1 default
bash ci/cef/perf/run.sh damage
LONG_IDLE=1 bash ci/cef/perf/run.sh idle
```

Omit `BASELINE` for a single build. Set `RATE` and `SCALE` to change the virtual monitor from the default 3840 × 2160 at 120 Hz and 150%. The low-memory test sets a preference. It does not impose a RAM limit. Run one workload at a time and keep stdout separate from diagnostics on stderr.

## Launch to first visible window

[Startup](startup.py) timestamps the parent just before starting the process. It pairs each new XDG surface with its first Wayland presentation feedback on the monotonic clock. For an additional window it starts timing before invoking the second process. GTK mapping, GTK paint and CEF callbacks are separate diagnostics. A private session's first process is reported separately. Subsequent processes share that session and its temporary profile. The harness rotates cases and alternates build order.

The table reports 20 launches per case per build, with nearest-rank p95. The reference was the previous Rust preview. Both builds used stock CEF 160 on x86_64 Bazzite 45, Ryzen 7 9800X3D, AMDGPU and Mutter 51.2 at the default virtual display settings.

| Command | Previous median | Updated median | Previous p95 | Updated p95 |
| --- | ---: | ---: | ---: | ---: |
| One local URL | 200.74 ms | **104.85 ms** | 223.07 ms | 114.36 ms |
| Three local URLs | 199.33 ms | **100.89 ms** | 228.03 ms | 123.00 ms |
| Native start page | 105.00 ms | 100.70 ms | 120.75 ms | 117.05 ms |
| Private start page | 102.38 ms | 111.15 ms | 123.80 ms | 118.14 ms |
| Another window in a running process | 43.11 ms | 40.78 ms | 49.53 ms | 44.52 ms |

A URL launch saved about 96 ms before the window appeared. With one URL the median first web paint callback came at 243.34 ms. Median early key dispatch took 0.38 ms. The private start page was 8.77 ms slower at the median in this run. An earlier 20-pair comparison measured 105.88 ms before and 104.09 ms after for a private window, so the direction varied across runs.

The first native launch in the new session took 356.54 ms. The tests did not flush filesystem caches or measure the first launch after boot.

The input check sends Shift 10 ms after the harness receives presentation feedback. This samples early GTK dispatch. CEF initialization occupied the GTK thread for a median 66.3 ms after that early key and can still delay subsequent input. The separate `interactions` test substitutes a slow helper and checks that closing, stopping, replacing a URL and editing the address bar during startup work through a probe timeout. A native window and a second native window must leave libcef unmapped.

## Other observations on the same host

- **Large library.** Across three temporary databases with 100,000 pages and 1,000 completed downloads, median History action time fell from 108.71 to 2.12 ms and Downloads from 205.17 to 4.74 ms. These times end at a follow-up D-Bus response. The updated browser painted its first populated rows after 23.80 and 20.24 ms respectively, measured from the original action. The script also searches for a record older than the first page.
- **Scrolling.** At 120 Hz the accelerated path presented 118.4 frames/s with a wheel and 119.4 with continuous input across five runs. The previous medians were 119.8 and 119.4. The updated p95 frame intervals were 8.48 and 8.43 ms. Low-memory mode reached 118.2 and 119.4 frames/s in one run. Full-page software scrolling remained expensive at 103.8 and 60.0 frames/s over three runs. These are top-level window presentations during steady synthetic input, 300 to 3,400 ms after input starts. They do not measure physical input latency. Set `NO_TRACE=1` for a CPU-only comparison without Wayland tracing.
- **Small software updates.** A 48 CSS pixel square animated on a fullscreen page. In a steady interval the software path copied 35,665,920 bytes across 121 paints, about 0.28 MiB per paint. A full 4K BGRA copy costs 31.64 MiB per paint. These figures exclude GPU uploads.
- **Idle.** One run used 72 MiB of proportional set size (PSS) on the native page, 417 MiB with one static page and 497 MiB with ten. A minute after closing all web tabs, main-thread voluntary context switches fell from roughly 950/s in the previous preview to 25/s. With a web tab open they remained around 947/s. The process tree still retained 400 MiB at one minute and 402 MiB at five minutes. PSS apportions shared pages and excludes some GPU memory. Power consumption requires separate measurement.

## Memory warning regression test

The `pressure` case uses a private D-Bus service that implements the low-memory warning signal. It waits one minute with four tabs open, sends a low warning, sends a critical warning with suspension disabled, then enables suspension with the oldest tab's site excluded and repeats the critical warning. It visits each background tab and checks the loopback server saw exactly one reload, for the oldest eligible tab. The system memory limit and host services remain unchanged.

Only the stock runtime was available for these runs. Repeat on the patched runtime, physical variable-refresh and HDR displays, ARM hardware and systems under real memory pressure before drawing conclusions for those targets.
