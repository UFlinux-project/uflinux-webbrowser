"""Measure the local preview. Only run through run.sh with a private test home."""

import contextlib
import http.server
import itertools
import json
import os
import re
import statistics
import subprocess
import sys
import threading
import time
from pathlib import Path

from gi.repository import Gio, GLib

home = Path.home()
assert home.name.startswith("uf-browser-review.") and home.parent == Path("/tmp")
assert os.environ["WAYLAND_DISPLAY"] == "wayland-review"
exe = os.environ["BROWSER"]
bus = Gio.bus_get_sync(Gio.BusType.SESSION)
app = "org.uflinux.WebBrowser"


def action(name):
    bus.call_sync(
        app,
        "/org/uflinux/WebBrowser/window/1",
        "org.gtk.Actions",
        "Activate",
        GLib.Variant("(sava{sv})", (name, [], {})),
        None,
        Gio.DBusCallFlags.NONE,
        3000,
    )


def sample(pid):
    found, missed = {}, 0

    def visit(p):
        nonlocal missed
        if p in found:
            return
        proc = Path("/proc") / str(p)
        try:
            cols = (proc / "stat").read_text().rsplit(") ", 1)[1].split()
            cpu = sum(map(int, cols[11:13]))
            found[p] = [cpu, 0]
            for t in (proc / "task").iterdir():
                for c in (t / "children").read_text().split():
                    visit(int(c))
            found[p][1] = int((proc / "smaps_rollup").read_text().split("Pss:")[1].split()[0])
        except (OSError, IndexError):
            missed += 1

    now = time.monotonic()
    switches = int(
        (Path("/proc") / str(pid) / "status")
        .read_text()
        .split("voluntary_ctxt_switches:")[1]
        .split()[0]
    )
    visit(pid)
    return now, found, missed, switches


def usage(a, b):
    dt = b[0] - a[0]
    ticks = sum(b[1][k][0] - a[1][k][0] for k in a[1].keys() & b[1].keys())
    return {
        "cpu": round(ticks * 100 / os.sysconf("SC_CLK_TCK") / dt, 2),
        "pss_MiB": round(sum(x[1] for x in b[1].values()) / 1024, 1),
        "processes": len(b[1]),
        "missing": max(a[2], b[2]),
        "churn": len(a[1].keys() ^ b[1].keys()),
        "main_voluntary_per_s": round((b[3] - a[3]) / dt, 1),
    }


@contextlib.contextmanager
def browser(*args, binary=exe, **changes):
    env = dict(os.environ, LD_LIBRARY_PATH=os.environ["SDK"], **changes)
    log = home / "browser.log"
    with log.open("wb") as out:
        p = subprocess.Popen([binary, *args], stderr=out, stdout=out, env=env)
        try:
            yield p, log
        except Exception:
            print(log.read_text(errors="replace")[-1600:], file=sys.stderr)
            raise
        finally:
            subprocess.run(["gapplication", "action", app, "quit"], timeout=4, check=False)
            try:
                assert p.wait(timeout=8) == 0
            except subprocess.TimeoutExpired:
                p.kill()
                p.wait()
                raise


def set_low_memory():
    if os.environ.get("TEST_LOW") == "1":
        import sqlite3

        path = Path(os.environ["XDG_DATA_HOME"]) / "uflinux-webbrowser/browser.db"
        path.parent.mkdir(parents=True, exist_ok=True)
        db = sqlite3.connect(path)
        db.executescript(
            "CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL); INSERT INTO settings VALUES('low','1');"
        )
        db.close()


def idle():
    with browser() as (p, _log):

        def read(stage, settle=2):
            time.sleep(settle)
            a = sample(p.pid)
            time.sleep(3)
            b = sample(p.pid)
            parts = {k: 0 for k in ("Pss_Anon", "Pss_File", "Pss_Shmem")}
            roles = {}
            for child, (_, kb) in b[1].items():
                proc = Path("/proc") / str(child)
                m = re.search(rb"--type=([^\x00 ]+)", (proc / "cmdline").read_bytes())
                role = m[1].decode() if m else "main"
                roles[role] = roles.get(role, 0) + kb
                fields = dict(
                    row.split(":", 1)
                    for row in (proc / "smaps_rollup").read_text().splitlines()[1:]
                    if ":" in row
                )
                for k in parts:
                    parts[k] += int(fields[k].split()[0])
            print(
                json.dumps(
                    dict(
                        stage=stage,
                        parts_KiB=parts,
                        roles_KiB=roles,
                        cef="libcef.so" in Path(f"/proc/{p.pid}/maps").read_text(),
                        **usage(a, b),
                    )
                )
            )

        read("native")
        subprocess.run([exe, base + "/static/0"], check=True, timeout=10)
        read("one", 3)
        subprocess.run(
            [exe, *[base + "/static/" + str(i) for i in range(1, 10)]], check=True, timeout=10
        )
        read("ten", 4)
        for i in range(10):
            action("close")
            time.sleep(0.28)
        read("back_to_native", 4)
        if os.environ.get("TEST_LOW") != "1" and os.environ.get("BRIEF") != "1":
            read("back_plus_60s", 50)
            if os.environ.get("LONG_IDLE") == "1":
                read("back_plus_300s", 237)


requests = []


class Local(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        reports.append(json.loads(self.rfile.read(int(self.headers["Content-Length"]))))
        self.send_response(204)
        self.end_headers()

    def do_GET(self):
        if self.path.startswith("/static/"):
            requests.append(self.path)
            html = (
                "<!doctype html><title>Tab " + self.path + "</title><p>Static test page</p>"
            ).encode()
        elif self.path == "/damage":
            html = b"""<!doctype html><div style="width:48px;height:48px"></div>
            <script>const box = document.querySelector("div");
            let on = false;
            function paint() {
              box.style.background = (on = !on) ? "navy" : "lime";
              requestAnimationFrame(paint);
            }
            paint();</script>"""
        elif self.path == "/scroll":
            html = scroll_page()
        else:
            self.send_response(204)
            self.end_headers()
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(html)


def scroll_page():
    html = (Path(os.environ["ROOT"]) / "ci/cef/scroll.html").read_text()
    # Keep the original page layout. Drive it with real Wayland axis events.
    return (
        html.split("  let start, animation;")[0]
        + """
    const stamps = [];
    document.addEventListener("scroll", () => stamps.push(performance.now()), {passive:true});
    let lastY = 0;
    setInterval(() => {
      if (!stamps.length || performance.now()-stamps.at(-1)<300) return;
      navigator.sendBeacon("/scroll", JSON.stringify({events:stamps,dy:scrollY-lastY,
        width:innerWidth,height:innerHeight,dpr:devicePixelRatio}));
      lastY=scrollY;
      stamps.length=0;
    },150);
    </script>"""
    ).encode()


class Input:
    name = "org.gnome.Mutter.RemoteDesktop"

    def __init__(self):
        self.path = bus.call_sync(
            self.name,
            "/org/gnome/Mutter/RemoteDesktop",
            self.name,
            "CreateSession",
            None,
            None,
            Gio.DBusCallFlags.NONE,
            4000,
        )[0]
        self.send("Start")

    def send(self, name, sig=None, *args):
        return bus.call_sync(
            self.name,
            self.path,
            self.name + ".Session",
            name,
            GLib.Variant(sig, args) if sig else None,
            None,
            Gio.DBusCallFlags.NONE,
            4000,
        )

    def key(self, symbol):
        for down in (True, False):
            self.send("NotifyKeyboardKeysym", "(ub)", symbol, down)

    def center(self):
        for dx, dy in [(-10000, -10000), (1210, 680), (6, 5)]:
            self.send("NotifyPointerMotionRelative", "(dd)", dx, dy)
            time.sleep(0.1)

    def drive(self, kind):
        start = time.monotonic()
        n, period = (48, 0.075) if kind == "wheel" else (450, 0.008)
        for i in range(n):
            time.sleep(max(0, start + i * period - time.monotonic()))
            if kind == "wheel":
                self.send("NotifyPointerAxisDiscrete", "(ui)", 0, 1)
            else:
                self.send("NotifyPointerAxis", "(ddu)", 0, 6.0, 0)
        if kind == "touchpad":
            time.sleep(0.15)
            self.send("NotifyPointerAxis", "(ddu)", 0, 0.0, 1)
        return start


def cadence(times, rate):
    intervals = sorted(y - x for x, y in itertools.pairwise(times))
    assert len(intervals) > 3
    return {
        "n": len(intervals),
        "fps": round(1000 / statistics.mean(intervals), 2),
        "p95": round(intervals[int(len(intervals) * 0.95)], 2),
        "p99": round(intervals[int(len(intervals) * 0.99)], 2),
        "longest": round(max(intervals), 2),
        "over_1_5": sum(d > 1500 / rate for d in intervals),
    }


reports = []


def scroll_test():
    rate = int(os.environ["RATE"])
    trace_enabled = os.environ.get("NO_TRACE") != "1"
    device = Input()
    options = {
        "default": {},
        "gtk": {"UFLINUX_WEBBROWSER_FRAME_PACING": "gtk"},
        "bgra": {"UFLINUX_WEBBROWSER_DMABUF": "0"},
        "bgra_internal": {
            "UFLINUX_WEBBROWSER_DMABUF": "0",
            "UFLINUX_WEBBROWSER_FRAME_PACING": "internal",
        },
    }
    rounds = int(sys.argv[2])
    modes = sys.argv[3:] or list(options)
    for r in range(rounds):
        for mode in modes:
            reports.clear()
            with browser(
                base + "/scroll", WAYLAND_DEBUG="client" if trace_enabled else "", **options[mode]
            ) as (p, log):
                time.sleep(1.6)
                action("fullscreen")
                time.sleep(0.8)
                device.center()
                for kind in ("wheel", "touchpad"):
                    time.sleep(0.45)
                    a = sample(p.pid)
                    t = device.drive(kind)
                    b = sample(p.pid)
                    time.sleep(0.85)
                    trace = log.read_text(errors="replace")
                    assert "shared capture unavailable" not in trace
                    if trace_enabled:
                        assert "clock_id(1)" in trace
                    frames = [
                        int(s) * 1000 + int(ns) / 1e6
                        for s, ns in re.findall(r"\.presented\(0, (\d+), (\d+),", trace)
                    ]
                    active = [f - t * 1000 for f in frames if 300 <= f - t * 1000 <= 3400]
                    assert len(reports) == 1, [len(report["events"]) for report in reports]
                    js = reports.pop()
                    events = js.pop("events")
                    assert len(events) > 3
                    dom = cadence([ts for ts in events if 300 <= ts - events[0] <= 3400], rate)
                    result = dict(
                        rate=rate,
                        mode=mode,
                        run=r + 1,
                        kind=kind,
                        **js,
                        **usage(a, b),
                        dom=dom,
                        presentation=cadence(active, rate) if trace_enabled else None,
                        present_ms=[round(f, 3) for f in active],
                    )
                    print(json.dumps(result))
        modes = modes[1:] + modes[:1]
    device.send("Stop")


def library():
    """Time serialized window actions with a subsequent same-connection barrier."""
    import sqlite3

    dbpath = Path(os.environ["XDG_DATA_HOME"]) / "uflinux-webbrowser/browser.db"
    dbpath.parent.mkdir(parents=True, exist_ok=True)
    schema = """CREATE TABLE pages(uri TEXT PRIMARY KEY, title TEXT NOT NULL, visited INTEGER, favorite INTEGER DEFAULT 0);
    CREATE TABLE transfers(id TEXT PRIMARY KEY,path TEXT,name TEXT,site TEXT,source TEXT,mime TEXT,started INTEGER,updated INTEGER,received INTEGER,total INTEGER,state TEXT);"""
    db = sqlite3.connect(dbpath)
    db.executescript(schema)
    pages, downloads = int(sys.argv[2]), int(sys.argv[3])
    db.executemany(
        "INSERT INTO pages VALUES(?,?,?,?)",
        (
            (
                f"https://host{i % 173}.example.test/articles/{i:06d}/?item={i:06d}",
                f"Article {i:06d} about browser performance",
                None if i % 500 == 0 else i // 4,
                i % 50 == 0,
            )
            for i in range(pages)
        ),
    )
    db.executemany(
        "INSERT INTO transfers VALUES(?,?,?,?,?,?,?,?,?,?,?)",
        (
            (
                str(i),
                f"/tmp/example-{i}.txt",
                f"example-{i}.txt",
                "example.test",
                "",
                "text/plain",
                1700000000 + i,
                1700000001 + i,
                500,
                500,
                "complete",
            )
            for i in range(downloads)
        ),
    )
    db.commit()
    db.close()
    device = Input()
    device.key(0xFFE1)
    with browser(UFLINUX_WEBBROWSER_STARTUP_STATS="1") as (p, log):
        time.sleep(2)

        def barrier():
            bus.call_sync(
                app,
                "/org/uflinux/WebBrowser/window/1",
                "org.gtk.Actions",
                "List",
                None,
                None,
                Gio.DBusCallFlags.NONE,
                10000,
            )

        def test(name):
            t = time.perf_counter_ns()
            if name != "control":
                action(name)
            barrier()
            return round((time.perf_counter_ns() - t) / 1e6, 3)

        for name in ("control", "new", "history", "downloads"):
            if name == "downloads":
                action("escape")
                time.sleep(0.8)
            before = sample(p.pid)
            timings = []
            for _ in range(5 if name in ("control", "new") else 1):
                start = time.monotonic_ns()
                timings.append(test(name))
                time.sleep(0.5)
                if name == "new":
                    action("close")
                    time.sleep(0.45)
            after = sample(p.pid)
            ready = None
            if name in ("history", "downloads") and (pages if name == "history" else downloads):
                marker = f"uflinux-startup {name}-rows "
                trace = log.read_text(errors="replace")
                if marker in trace:
                    stamp = int(trace.split(marker)[1].split()[0])
                    ready = round((stamp * 1000 - start) / 1e6, 2)
                    if name == "downloads":
                        # Only the oldest entry matches. It is outside the first page.
                        for c in "example-0.txt":
                            device.key(ord(c))
                        time.sleep(0.8)
                        assert log.read_text(errors="replace").count(marker) >= 2
                elif "uflinux-startup main " in trace:
                    raise RuntimeError(f"No {name} rows painted")
            print(
                json.dumps(
                    {
                        "pages": pages,
                        "downloads": downloads,
                        "action": name,
                        "ms": timings,
                        "rows_ms": ready,
                        "pss_before": round(before[1][p.pid][1] / 1024, 1),
                        "pss_after": round(after[1][p.pid][1] / 1024, 1),
                        "processes": len(after[1]),
                    }
                )
            )
        if "CRITICAL" in log.read_text(errors="replace"):
            raise RuntimeError("GTK criticals in run")
    device.send("Stop")


def damage():
    with browser(
        base + "/damage", UFLINUX_WEBBROWSER_DMABUF="0", UFLINUX_WEBBROWSER_FRAME_STATS="1"
    ) as (_, log):
        time.sleep(1.5)
        action("fullscreen")
        time.sleep(4)
        samples = []
        for line in log.read_text().splitlines():
            if "backend=bgra" in line and "transfer_bytes=" in line:
                samples.append(dict(re.findall(r"(\w+)=([\w.]+)", line)))
        if len(samples) < 3:
            raise RuntimeError("Not enough software transfer reports")
        print(json.dumps(samples[-2:]))


def pressure():
    """Simulate warnings on a private D-Bus without pressuring the host."""
    import sqlite3

    name = "org.freedesktop.LowMemoryMonitor"
    result = bus.call_sync(
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "RequestName",
        GLib.Variant("(su)", (name, 4)),
        None,
        Gio.DBusCallFlags.NONE,
        4000,
    )
    assert result[0] == 1
    other = base.replace("127.0.0.1", "localhost")
    urls = [
        base + "/static/protected",
        other + "/static/old",
        other + "/static/new",
        base + "/static/active",
    ]
    with browser(
        urls[0],
        GIO_USE_MEMORY_MONITOR="dbus",
        DBUS_SYSTEM_BUS_ADDRESS=os.environ["DBUS_SESSION_BUS_ADDRESS"],
    ):
        # Give each tab an unambiguous inactivity order.
        time.sleep(2)
        for url in urls[1:]:
            subprocess.run([exe, url], check=True, timeout=6)
            time.sleep(1)
        assert requests == ["/static/protected", "/static/old", "/static/new", "/static/active"], (
            requests
        )
        requests.clear()
        db = sqlite3.connect(Path(os.environ["XDG_DATA_HOME"]) / "uflinux-webbrowser/browser.db")

        def warn(level, suspend, exceptions):
            with db:
                db.executemany(
                    "INSERT OR REPLACE INTO settings(key,value) VALUES(?,?)",
                    [("suspend", suspend), ("suspend-exceptions", exceptions)],
                )
            bus.emit_signal(
                None,
                "/org/freedesktop/LowMemoryMonitor",
                name,
                "LowMemoryWarning",
                GLib.Variant("(y)", (int(level),)),
            )
            time.sleep(1)

        print("Waiting for the one-minute minimum inactivity period", file=sys.stderr)
        time.sleep(61)
        warn(Gio.MemoryMonitorWarningLevel.LOW, "1", "")
        warn(Gio.MemoryMonitorWarningLevel.CRITICAL, "0", "")
        warn(Gio.MemoryMonitorWarningLevel.CRITICAL, "1", "127.0.0.1")
        db.close()
        assert not requests, requests
        for _ in range(3):
            action("prev-tab")
            time.sleep(1)
        assert requests == ["/static/old"], requests
        print("PASS only the oldest eligible tab reloaded after critical pressure")


def interactions():
    """Exercise actions during startup while a disposable helper delays CEF."""
    import shutil

    binary = home / "webbrowser"
    shutil.copy2(exe, binary)
    helper = home / "uflinux-codec-probe"
    helper.write_text('#!/bin/sh\necho $$ >> "$HOME/probes"\nexec sleep 8\n')
    helper.chmod(0o700)
    device = Input()
    device.key(0xFFE1)

    def wait_for(predicate, message):
        end = time.monotonic() + 6
        while not predicate():
            if time.monotonic() > end:
                raise RuntimeError(message)
            time.sleep(0.01)

    try:
        urls = [base + "/static/" + x for x in ("old", "stop", "close")]
        with browser(*urls, binary=binary, UFLINUX_WEBBROWSER_STARTUP_STATS="1") as (_, log):
            wait_for(lambda: (home / "probes").exists(), "no probe")
            action("close")
            action("stop")
            action("prev-tab")
            action("location")
            for c in base + "/static/replaced":
                device.key(ord(c))
                time.sleep(0.004)
            device.key(0xFF0D)
            time.sleep(0.12)
            action("location")
            for c in base + "/static/typed":
                device.key(ord(c))
                time.sleep(0.004)
            wait_for(lambda: "/static/replaced" in requests, "pending URL was not replaced")
            wait_for(lambda: "web-paint" in log.read_text(), "no web paint after timeout")
            assert requests == ["/static/replaced"], requests
            device.key(0xFF0D)
            wait_for(lambda: "/static/typed" in requests, "mount overwrote the address entry")
            assert requests == ["/static/replaced", "/static/typed"], requests
            trace = log.read_text()
            assert trace.index("window-painted") < trace.index("cef-start")
            assert trace.count("cef-start") == 1
            probes = (home / "probes").read_text().splitlines()
            assert len(probes) == 1 and not Path("/proc", probes[0]).exists()
            print("PASS pending close, stop, replace, address focus and probe timeout")
    finally:
        device.send("Stop")


if __name__ == "__main__":
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Local)
    base = "http://127.0.0.1:" + str(server.server_port)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    if sys.argv[1] in ("idle", "scroll"):
        set_low_memory()
    if sys.argv[1] == "startup":
        import startup

        startup.run(base, int(sys.argv[2]), Input())
    elif sys.argv[1] == "damage":
        damage()
    elif sys.argv[1] == "pressure":
        pressure()
    elif sys.argv[1] == "interactions":
        interactions()
    elif sys.argv[1] == "idle":
        idle()
    elif sys.argv[1] == "library":
        library()
    else:
        scroll_test()
