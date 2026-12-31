#!/usr/bin/env python3
"""LLVM 23 JSON distributor. Commit completed objects across runner lifetimes."""

import hashlib
import json
import os
import re
import subprocess
import sys
import time
from concurrent.futures import FIRST_COMPLETED, ThreadPoolExecutor, wait
from functools import cache
from itertools import islice
from pathlib import Path


@cache
def digest(path):
    with open(path, "rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


# LLD appends a hexadecimal PID to members of both native archives and Rust
# rlibs, including references in importing modules' indexes. Keep the member
# name, archive offset and module number when normalizing these paths.
MEMBER = re.compile(rb"(\.(?:a|rlib)\([^\n]+? at [0-9]+\)\.[0-9]+\.)[0-9A-Fa-f]+(\.o)")


def backend_flags(target, phase):
    # LLD invokes Clang directly, bypassing cross.sh. LLVM 23 also omits
    # the linker's -mllvm backend options from the distributor JSON.
    flags = ["-mllvm", "-inlinehint-threshold=360"]
    if target == "powerpc64le-alpine-linux-musl":
        flags += ["-mcpu=power8", "-mabi=elfv2"]
    elif target == "riscv64-alpine-linux-musl":
        flags += ["-march=rv64gc", "-mabi=lp64d"]
    if phase == "use":
        flags += ["-mllvm", "-enable-ext-tsp-block-placement=1"]
    return flags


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
        if obj.is_file() and obj.stat().st_size:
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

    # Only queue one job per worker. On an error we wait for running compilers,
    # not every remaining module. Refill in completion order to avoid stalls.
    remaining = iter(jobs)
    with ThreadPoolExecutor(max_workers=workers) as pool:
        active = {pool.submit(run, job) for job in islice(remaining, workers)}
        while active:
            done, active = wait(active, return_when=FIRST_COMPLETED)
            for future in done:
                stats[future.result()] += 1
                i = sum(stats.values())
                if i % 1000 == 0:
                    print(f"DTLTO {i}/{len(jobs)} {stats}", flush=True)
            active.update(pool.submit(run, job) for job in islice(remaining, len(done)))
    return stats


def main():
    data = json.loads(Path(sys.argv[-1]).read_text())
    common = data["common"]
    step = os.environ["STEP"]
    if step not in ("backend", "link") or Path(common["linker_output"]).name != "libcef.so":
        raise ValueError("Unexpected DTLTO invocation")
    target = os.environ["CTARGET"]
    if "--target=" + target not in common["args"]:
        raise ValueError(f"DTLTO target mismatch: {common['args']}")
    common["args"] += backend_flags(target, os.environ["UF_PHASE"])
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
