#!/usr/bin/env python3
"""LLVM 23 JSON distributor. Commit completed objects across runner lifetimes."""

import hashlib
import json
import os
import re
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from functools import cache
from pathlib import Path


@cache
def digest(path):
    with open(path, "rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


# LLD appends a hexadecimal process ID even inside the bitcode index for
# archive members. Normalize only this LLVM-generated component.
MEMBER = re.compile(rb"(\.a\([^\n]+? at [0-9]+\)\.[0-9]+\.)[0-9A-Fa-f]+(\.o)")


def key(common, job, context):
    # LLD inserts its PID into index and output paths on every invocation.
    # The *contents* of the summary and imported bitcode must still match.
    args = [a for a in job["args"] if not a.startswith("-fthinlto-index=")]
    args[args.index("-o") + 1] = "<output>"
    paths = common["inputs"] + job["inputs"]
    if any(MEMBER.search(os.fsencode(path)) for path in paths):
        args = [os.fsdecode(MEMBER.sub(rb"\1PID\2", os.fsencode(a))) for a in args]
        inputs = []
        for path in paths:
            if path.endswith(".thinlto.bc"):
                with open(path, "rb") as f:
                    ir = subprocess.check_output(["llvm-dis", "-o", "-", "-"], stdin=f)
                inputs.append(hashlib.sha256(MEMBER.sub(rb"\1PID\2", ir)).hexdigest())
            else:
                inputs.append(digest(path))
    else:
        inputs = [digest(path) for path in paths]
    record = [context, common["args"], args, inputs]
    return hashlib.sha256(json.dumps(record).encode()).hexdigest()


def distribute(data, root, step, context, workers, deadline, shard=0, width=1):
    common = data["common"]
    jobs = data["jobs"]
    if not jobs or "-O2" not in common["args"]:
        raise ValueError("Missing optimized ThinLTO jobs")
    if not 0 <= shard < width or (step == "link" and width != 1):
        raise ValueError("Invalid ThinLTO shard")
    if width > 1:
        # Select by the stable input name, never LLD's temporary output PID.
        # The full content key is still mandatory on both backend and link.
        def owner(job):
            name = MEMBER.sub(rb"\1PID\2", os.fsencode(job["args"][0]))
            return int.from_bytes(hashlib.sha256(name).digest(), "big") % width

        jobs = [job for job in jobs if owner(job) == shard]
    cache = root / "backend"
    cache.mkdir(exist_ok=True)
    stats = {"compiled": 0, "restored": 0, "pending": 0}

    # Each worker only reads the immutable inputs of one already completed
    # Ninja frontend build. The final link may only consume verified results.
    def run(job):
        if len(job["outputs"]) != 1:
            raise ValueError("Unexpected secondary DTLTO outputs")
        if step == "backend" and time.time() >= deadline:
            return "pending"
        out = Path(job["outputs"][0])
        obj = cache / key(common, job, context)
        if obj.is_file():
            if step == "link":
                out.unlink(missing_ok=True)
                os.link(obj, out)
            return "restored"
        if step == "link":
            raise ValueError(f"Unmatched ThinLTO module {job['args'][0]}")
        if time.time() >= deadline:
            return "pending"
        subprocess.run(common["args"] + job["args"], check=True)
        if not out.stat().st_size:
            raise ValueError(f"Empty object {out}")
        out.replace(obj)
        return "compiled"

    with ThreadPoolExecutor(max_workers=workers) as pool:
        for i, status in enumerate(pool.map(run, jobs), 1):
            stats[status] += 1
            if i % 1000 == 0:
                print(f"DTLTO {i}/{len(jobs)} {stats}", flush=True)
    return stats


def main():
    data = json.loads(Path(sys.argv[-1]).read_text())
    common = data["common"]
    step = os.environ["STEP"]
    if step not in ("backend", "link") or Path(common["linker_output"]).name != "libcef.so":
        raise ValueError("Unexpected DTLTO invocation")
    if not any(
        a.startswith("--target=" + os.environ["CTARGET"].split("-")[0]) for a in common["args"]
    ):
        raise ValueError(f"DTLTO target mismatch: {common['args']}")
    # LLVM 23 does not forward the linker's -mllvm backend flags in JSON.
    # Mirror Chromium's ThinLTO inlining and PGO block-placement settings.
    common["args"] += ["-mllvm", "-inlinehint-threshold=360"]
    # LLD invokes the backend Clang directly, bypassing our cross wrapper.
    if os.environ["CTARGET"] == "powerpc64le-alpine-linux-musl":
        common["args"].append("-mcpu=power8")
    if os.environ.get("UF_PHASE") == "use":
        common["args"] += ["-mllvm", "-enable-ext-tsp-block-placement=1"]
    stats = distribute(
        data,
        Path("/build"),
        step,
        os.environ["ENGINE_KEY"],
        int(os.environ["JOBS"]),
        int(os.environ["DEADLINE"]) - 300,
        int(os.environ.get("SHARD", "0")) if step == "backend" else 0,
        int(os.environ.get("WORKERS", "1")) if step == "backend" else 1,
    )
    print("DTLTO", stats, flush=True)
    Path("/control/diagnostics/dtlto.json").write_text(
        json.dumps({**stats, "args": common["args"]})
    )
    if step == "backend":
        # LLD cleans its own temporary modules. The next invocation re-indexes
        # and either continues distribution or supplies the cached native files.
        Path("/control/backend-state").write_text("pending" if stats["pending"] else "complete")
        return 75
    return 0


if __name__ == "__main__":
    sys.exit(main())
