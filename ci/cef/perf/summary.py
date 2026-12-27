"""Summarize repeated launch measurements, excluding the session's first process."""

import collections
import json
import math
import statistics
import sys


def report(rows):
    groups = collections.defaultdict(list)
    for row in rows:
        if row["case"] == "first_session":
            print(f"First process in the session: {row['window_ms']:.2f} ms")
            continue
        groups[row["case"], row["build"]].append(row)

    print(f"{'Case':<10} {'Build':<10} {'Metric':<18} {'n':>3} {'Median ms':>10} {'p95 ms':>10}")
    for (case, build), group in sorted(groups.items()):
        for metric in ("window_ms", "extra_ms", "key_dispatch_ms", "web-paint_ms"):
            values = sorted(r[metric] for r in group if metric in r)
            if not values:
                continue
            n = len(values)
            median = statistics.median(values)
            p95 = values[math.ceil(0.95 * n) - 1]
            print(f"{case:<10} {build:<10} {metric:<18} {n:>3} {median:>10.2f} {p95:>10.2f}")


if __name__ == "__main__":
    report(json.loads(line) for line in sys.stdin if line.strip())
