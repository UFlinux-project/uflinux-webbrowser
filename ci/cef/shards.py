"""Split Samurai's Chromium graph at one wide, dependency-independent set of objects."""

import json
import re
import sys
from collections import defaultdict
from functools import cache
from pathlib import Path


def partition(graph, workers):
    # Samurai -t graph emits box nodes for paths and ellipses for multi-input
    # rules. Keep every edge (including order-only and single-input rules).
    paths, compilers = {}, set()
    inputs = defaultdict(list)
    for line in graph:
        if not line.startswith('"'):
            continue
        fields = line.split('"', 4)
        src, dst = fields[1], fields[3]
        if fields[2] == " -> ":
            inputs[dst].append(src)
        elif "shape=ellipse" in fields[4]:
            if dst in ("cc", "cxx", "snapshot_cc", "snapshot_cxx"):
                compilers.add(src)
        else:
            paths[src] = dst

    objects = {
        node: deps[0]
        for node, deps in inputs.items()
        if len(deps) == 1 and deps[0] in compilers and paths[node].endswith(".o")
    }
    if not objects:
        raise ValueError("No Chromium object rules in Ninja graph")

    @cache
    def depth(node):
        return int(node in objects) + max(map(depth, inputs.get(node, ())), default=0)

    # A generated header may itself depend on a compiled generator. At each
    # possible cut, reserve all such ancestors for the single prerequisite job.
    # Choose the cut that leaves the most independent compilations.
    best = set()
    for limit in sorted({depth(obj) for obj in objects}):
        candidates = {obj for obj in objects if depth(obj) <= limit}
        seen = set()
        stack = [objects[obj] for obj in candidates]
        while stack:
            node = stack.pop()
            if node not in seen:
                seen.add(node)
                stack.extend(inputs.get(node, ()))
        if len(candidates - seen) > len(best):
            best = candidates - seen
    prerequisites = {paths[n] for obj in best for n in inputs[objects[obj]] if n in inputs}
    shards = [[] for _ in range(workers)]
    # Adjacent files tend to have similar cost. Stripe each directory across runners.
    for index, name in enumerate(sorted(paths[obj] for obj in best)):
        shards[index % workers].append(name)
    if not all(shards):
        raise ValueError("Too few independent compiler commands")
    return sorted(prerequisites), shards


def manifest(out, name, targets):
    def escape(path):
        if not re.fullmatch(r"[a-zA-Z0-9_/.$+@=,() :~-]+", path):
            raise ValueError(f"Unexpected Ninja path {path!r}")
        return path.replace("$", "$$").replace(" ", "$ ").replace(":", "$:")

    (out / f"uf-{name}.ninja").write_text(
        "include uf-main.ninja\nbuild uf-work: phony " + " ".join(map(escape, targets)) + "\n"
    )


def keep_depfiles(path, prefix):
    # GN emits "deps = gcc" even when depsformat is unset. Preserve .o.d
    # directly for these rules instead of merging binary .ninja_deps node IDs.
    text = path.read_text()
    pattern = rf"(?m)(^rule {prefix}(?:cc|cxx)\n(?:  [^\n]+\n)*?  depfile = [^\n]+\n)  deps = gcc\n"
    text, count = re.subn(pattern, r"\1", text)
    if count != 2:
        raise ValueError(f"Unexpected cc/cxx dependency rules in {path}")
    path.write_text(text)


def freeze_graph(out):
    # Chromium actions can depend on build.ninja even under -f. If GN runs
    # again it overwrites the edited toolchains and Samurai consumes the .o.d
    # files. Treat the two generated files as ordinary inputs for this phase.
    text = (out / "build.ninja").read_text()
    for edge in ("build.ninja.stamp: gn", "build.ninja: phony build.ninja.stamp"):
        text, count = re.subn(rf"(?m)^build {re.escape(edge)}\n(?:  [^\n]*\n)*", "", text)
        if count != 1:
            raise ValueError(f"Unexpected GN regeneration edge: {edge}")
    (out / "uf-main.ninja").write_text(text)


def plan(out, graph, workers):
    prerequisites, shards = partition(graph, workers)
    keep_depfiles(out / "toolchain.ninja", "")
    if (out / "snapshot/toolchain.ninja").exists():
        keep_depfiles(out / "snapshot/toolchain.ninja", "snapshot_")
    freeze_graph(out)
    manifest(out, "shared", prerequisites)
    for number, targets in enumerate(shards):
        manifest(out, number, targets)
        (out / f"uf-{number}.json").write_text(json.dumps(targets))
    print(
        "Shared targets:", len(prerequisites), "C/C++ objects per worker:", list(map(len, shards))
    )


def collect(out, number, before, fragment, listing):
    # Export only completed members of this shard, never another worker's
    # generators, GN files, binary .ninja_deps or interrupted compiler outputs.
    targets = set(json.loads((out / f"uf-{number}.json").read_text()))
    records = {}
    with (out / ".ninja_log").open() as log:
        if log.readline() != "# ninja log v5\n":
            raise ValueError("Unsupported Samurai log format")
        for line in log:
            fields = line.rstrip("\n").split("\t")
            if len(fields) == 5 and fields[3] in targets and line.endswith("\n"):
                records[fields[3]] = line
    changed = []
    with fragment.open("w") as log:
        for name, line in records.items():
            obj = out / name
            if not obj.exists() or obj.stat().st_ctime_ns <= before:
                continue
            dep = out / (name + ".d")
            if not obj.stat().st_size or not dep.stat().st_size:
                raise ValueError(f"Missing object or dependencies for {name}")
            changed.extend((obj, dep))
            log.write(line)
    if not changed:
        raise ValueError("No new objects completed in this shard")
    listing.write_bytes(b"".join(str(path).encode() + b"\0" for path in [fragment, *changed]))
    print("Completed objects:", len(changed) // 2)


if __name__ == "__main__":
    out = Path("src/out/bld")
    if sys.argv[1] == "plan":
        plan(out, sys.stdin, int(sys.argv[2]))
    elif sys.argv[1] == "collect":
        collect(
            out,
            int(sys.argv[2]),
            Path("/tmp/before").stat().st_mtime_ns,
            Path("uf-fragment"),
            Path("/tmp/changed"),
        )
    else:
        raise SystemExit("Expected plan or collect")
