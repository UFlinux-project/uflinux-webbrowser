#!/usr/bin/env python3
"""Sample the browser and its live descendants without double-counting shared pages."""
from pathlib import Path
import sys


def descendants(pid):
    yield pid
    for children in Path(f"/proc/{pid}/task").glob("*/children"):
        try:
            pids = children.read_text().split()
        except OSError:
            continue
        for child in pids:
            yield from descendants(child)


def main(pid, scenario):
    pss = 0
    missing = 0
    processes = set(descendants(pid))
    for process in processes:
        try:
            data = Path(f"/proc/{process}/smaps_rollup").read_text()
            pss += int(next(line.split()[1] for line in data.splitlines() if line.startswith("Pss:")))
        except (OSError, StopIteration):
            missing += 1
    print(f"{scenario}  {len(processes)} processes, {pss / 1024:.1f} MiB PSS"
          f" across readable processes, {missing} unavailable")


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
