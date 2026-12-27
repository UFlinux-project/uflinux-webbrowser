"""Measure exec to compositor presentation in the private run.sh session."""

import json
import os
import re
import subprocess
import threading
import time
from pathlib import Path

app = "org.uflinux.WebBrowser"

CLOCK = time.monotonic_ns


def measure(binary, args, device, second=False):
    # All environment setup must precede the parent timestamp. Keep reading
    # stderr during CEF initialization so the Wayland trace cannot block GTK.
    env = dict(
        os.environ,
        WAYLAND_DEBUG="client",
        LD_LIBRARY_PATH=os.environ["SDK"],
        UFLINUX_WEBBROWSER_STARTUP_STATS="1",
    )
    start = CLOCK()
    process = subprocess.Popen(
        [binary, *args], env=env, stderr=subprocess.PIPE, stdout=subprocess.DEVNULL
    )
    frames, marks = [], {}

    def trace():
        surfaces, pending, done = set(), {}, set()
        monotonic = False
        for line in process.stderr:
            if b".clock_id(1)" in line:
                monotonic = True
            if m := re.search(rb"uflinux-startup ([a-z-]+) (\d+) us", line):
                marks.setdefault(m[1].decode(), int(m[2]) * 1000)
            if m := re.search(
                rb"\.get_xdg_surface\(new id xdg_surface#\d+, wl_surface#(\d+)\)", line
            ):
                surfaces.add(m[1])
            m = re.search(
                rb"\.feedback\(wl_surface#(\d+), new id wp_presentation_feedback#(\d+)\)", line
            )
            if m and m[1] in surfaces:
                pending[m[2]] = m[1]
            if m := re.search(
                rb"wp_presentation_feedback#(\d+)\.presented\(0, (\d+), (\d+),", line
            ):
                surface = pending.pop(m[1], None)
                if surface and surface not in done and monotonic:
                    frames.append(int(m[2]) * 1000000000 + int(m[3]))
                    done.add(surface)

    worker = threading.Thread(target=trace, daemon=True)
    worker.start()

    def wait_for(predicate):
        deadline = time.monotonic() + 6
        while not predicate():
            if time.monotonic() >= deadline or process.poll() is not None:
                raise RuntimeError(("missing startup event", process.poll(), marks, frames))
            time.sleep(0.001)

    def ms(delta):
        return round(delta / 1e6, 2)

    try:
        wait_for(lambda: frames)
        result = {"window_ms": ms(frames[0] - start)}
        # A harmless modifier measures the time GTK takes to dispatch input.
        time.sleep(0.010)
        key = CLOCK()
        for down in (True, False):
            device.send("NotifyKeyboardKeycode", "(ub)", 42, down)
        if "main" in marks:
            wait_for(lambda: "first-key" in marks)
            result["key_dispatch_ms"] = ms(marks["first-key"] - key)
            if args and args[0].startswith("http"):
                wait_for(lambda: "web-paint" in marks)
                assert marks["window-painted"] <= marks["cef-start"]
            for name, value in marks.copy().items():
                result[name + "_ms"] = ms(value - start)
        time.sleep(0.26)
        if second:
            assert "libcef.so" not in Path(f"/proc/{process.pid}/maps").read_text()
            mark = CLOCK()
            subprocess.run(
                [binary, "--new-window"], check=True, timeout=4, env=env, stderr=subprocess.DEVNULL
            )
            wait_for(lambda: len(frames) >= 2)
            result["extra_ms"] = ms(frames[1] - mark)
        return result
    finally:
        if process.poll() is None:
            subprocess.run(["gapplication", "action", app, "quit"], timeout=4, check=False)
        try:
            assert process.wait(timeout=6) == 0
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
            raise
        worker.join(timeout=1)
        time.sleep(0.10)


def run(base, rounds, device):
    for down in (True, False):
        device.send("NotifyKeyboardKeycode", "(ub)", 42, down)
    time.sleep(0.05)
    cases = {
        "blank": [],
        "url": [base + "/static/0"],
        "private": ["--private-window"],
        "multi": [base + "/static/" + str(i) for i in range(3)],
    }
    binaries = {"candidate": os.environ["BROWSER"]}
    if "BASELINE" in os.environ:
        binaries["baseline"] = os.environ["BASELINE"]
    try:
        print(json.dumps(dict(case="first_session", **measure(binaries["candidate"], [], device))))
        order = list(cases)
        for i in range(rounds):
            for name in order:
                for build in list(binaries)[:: 1 if i % 2 == 0 else -1]:
                    sample = measure(binaries[build], cases[name], device, name == "blank")
                    print(json.dumps(dict(case=name, build=build, run=i + 1, **sample)))
            order = order[1:] + order[:1]
    finally:
        device.send("Stop")
