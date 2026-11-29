#!/usr/bin/env python3
"""Emit the GitHub Actions matrix and per-arch job chain from config/arches.json.

The pipeline cannot be a plain matrix: x86_64/aarch64 run natively and fit one
build job, while ppc64le (and riscv64, once enabled) run under qemu-user and have
to be split across a chain of jobs to stay inside the 6 h Actions limit. A matrix
cannot express "job N runs only if job N-1 did not finish", so this script emits
the whole graph as JSON and build.yml consumes it through `fromJSON`.

Usage:
  ci-matrix.py matrix             -> {"include":[...]} for the per-arch entry jobs
  ci-matrix.py chains             -> {"arches":{arch:{"chain":[...],...}}} job graph
  ci-matrix.py stages ARCH        -> stage count for one arch (used by workflow logic)
  ci-matrix.py list               -> enabled arches, one per line
  ci-matrix.py check [ARCH...]    -> validate the config (and an arch subset)
  ci-matrix.py check-workflow FILE-> assert build.yml's job ids match the chains
  ci-matrix.py json [ARCH]        -> the raw config, for debugging

`chains` is the command build.yml consumes: for every enabled arch it lists the
job names in order plus the parameters (runner, -j, thinlto-jobs, pgo/bolt,
qemu, stage window) those jobs need.

Exit non-zero if the config is inconsistent, so a bad edit fails at `checks`
instead of half-way through a 5 h build.
"""

from __future__ import annotations

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CONFIG = ROOT / "config" / "arches.json"

# GitHub Actions hard limits we plan against.
JOB_LIMIT_MINUTES = 360
# BOLT ships a runtime for these two only, and scripts/build-bolt.sh encodes it.
BOLT_ARCHES = ("x86_64", "aarch64")
# A chained job is only worth running if it gets a real window.
MIN_STAGE_WINDOW_MINUTES = 60


def fail(msg: str) -> None:
    sys.stderr.write(f"ci-matrix: {msg}\n")
    raise SystemExit(1)


def load() -> dict:
    with CONFIG.open() as fh:
        return json.load(fh)


def validate(cfg: dict) -> None:
    build = cfg.get("build")
    if not isinstance(build, dict):
        fail("config/arches.json needs a 'build' section")

    window = build.get("stage_window_minutes")
    timeout = build.get("timeout_minutes")
    if not isinstance(window, int) or not isinstance(timeout, int):
        fail("build.stage_window_minutes and build.timeout_minutes must be integers")
    if timeout > JOB_LIMIT_MINUTES - 5:
        fail(f"build.timeout_minutes {timeout} leaves no margin under the "
             f"{JOB_LIMIT_MINUTES} min Actions limit")
    if window > timeout:
        fail("build.stage_window_minutes must not exceed build.timeout_minutes")

    arches = cfg.get("arches")
    if not isinstance(arches, dict) or not arches:
        fail("config/arches.json has no arches")

    for arch, spec in arches.items():
        for key in ("runner", "jobs", "pgo", "bolt", "stages", "native"):
            if key not in spec:
                fail(f"{arch}: missing key {key!r}")
        if not isinstance(spec["runner"], str) or not spec["runner"]:
            fail(f"{arch}: runner must be a non-empty string")
        if spec["stages"] < 1:
            fail(f"{arch}: stages must be >= 1")
        if spec["jobs"] < 1:
            fail(f"{arch}: jobs must be >= 1")
        if spec["bolt"] and not spec["pgo"]:
            # BOLT is applied on top of the PGO + ThinLTO link; without PGO the
            # profile replay path has nothing to replay.
            fail(f"{arch}: bolt requires pgo")
        if spec["bolt"] and arch not in BOLT_ARCHES:
            fail(f"{arch}: BOLT is only supported on {' and '.join(BOLT_ARCHES)}")
        if spec["bolt"] and not spec["native"]:
            fail(f"{arch}: BOLT needs a native runner, it cannot sample under qemu-user")
        if not spec["native"] and spec["stages"] == 1:
            fail(f"{arch}: emulated arches must be split into stages")
        if spec["stages"] > 1:
            if window < MIN_STAGE_WINDOW_MINUTES:
                fail(f"{arch}: stage window {window} min is too short to make progress")
            total = window * spec["stages"]
            minimum = build.get("min_total_window_minutes", 0)
            if total < minimum:
                fail(f"{arch}: {spec['stages']} stages x {window} min = {total} min "
                     f"cannot cover the build (needs {minimum})")

    if not any(s.get("enabled", True) for s in arches.values()):
        fail("no arches are enabled")


def enabled(cfg: dict) -> dict[str, dict]:
    return {a: s for a, s in cfg["arches"].items() if s.get("enabled", True)}


def matrix_rows(cfg: dict, arches: list[str]) -> list[dict]:
    """Matrix rows: the per-arch data plus the runner/qemu spelling Actions wants."""
    params = arch_params(cfg)
    rows = []
    for arch in arches:
        if arch not in params:
            fail(f"{arch} is not an enabled arch")
        row = dict(params[arch])
        row["arch"] = arch
        row["runs_on"] = row.pop("runner")
        row["qemu"] = not row["native"]
        row["use_sccache"] = row.pop("sccache")
        row.pop("enabled")
        row.pop("last_build_job")
        rows.append(row)
    return rows


def cmd_matrix(cfg: dict, arches: list[str]) -> None:
    json.dump({"include": matrix_rows(cfg, arches)}, sys.stdout)


def cmd_resume_matrix(cfg: dict, arches: list[str]) -> None:
    """One row per (emulated arch, stage): a matrix cannot express the chain, so
    the chain is flattened and each row carries its stage number."""
    rows = []
    for row in matrix_rows(cfg, arches):
        for stage in range(1, row["stages"] + 1):
            item = dict(row)
            item["stage"] = stage
            item["window_minutes"] = cfg["build"]["stage_window_minutes"]
            rows.append(item)
    json.dump({"include": rows}, sys.stdout)


def cmd_check_workflow(cfg: dict, path: Path) -> None:
    """build.yml writes the `needs:` graph literally (Actions requires it to be
    static), so assert here that every job the chains describe exists in it."""
    try:
        text = path.read_text()
    except OSError as exc:
        fail(f"cannot read {path}: {exc}")
    jobs = set(re.findall(r"^  ([a-z][a-z0-9_-]*):\n", text, re.MULTILINE))
    required = {"checks", "matrix", "sources", "build-bolt", "final", "package",
                "collect", "sign", "release"}
    missing = sorted(required - jobs)
    if missing:
        fail(f"{path}: missing jobs: {', '.join(missing)}")
    max_stages = 0
    for arch, spec in chains_for(cfg, list(enabled(cfg))).items():
        for job in spec["chain"]:
            if job not in jobs:
                fail(f"{path}: chain for {arch} references missing job {job!r}")
        max_stages = max(max_stages, spec["stages"])
    # The resume chain is written out by hand (Actions needs a static `needs:`
    # graph), so the longest chain in the config must have a job per stage.
    for n in range(1, max_stages + 1):
        if f"resume-{n}" not in jobs:
            fail(f"{path}: no resume-{n} job, but an arch needs {max_stages} stages")
    sys.stderr.write(f"ci-matrix: {path} covers every job in the arch chains "
                     f"(longest chain: {max_stages} stage(s))\n")


def arch_params(cfg: dict) -> dict[str, dict]:
    """Per-arch data the workflow jobs run on, keyed by arch.

    `needs:` in GitHub Actions has to be a static list, so the job chains are
    written out literally in build.yml. What cannot be static is the data
    (runner, -j, stage window, whether BOLT applies) and which arches are
    enabled at all, so that is what this emits.
    """
    params = {}
    for arch, spec in enabled(cfg).items():
        params[arch] = {
            "enabled": True,
            "runner": spec["runner"],
            "jobs": int(spec["jobs"]),
            # thinlto_jobs 0 means "let the compiler decide", which is what
            # Alpine does on x86_64; aarch64 caps it because of runner RAM.
            "thinlto_jobs": int(spec.get("thinlto_jobs") or 0),
            "native": bool(spec["native"]),
            "pgo": bool(spec["pgo"]),
            "bolt": bool(spec["bolt"]),
            "bolt_target": spec.get("bolt_target"),
            "qemu_user": spec.get("qemu_user", arch),
            "qemu_machine": spec.get("machine"),
            "sccache": bool(spec.get("use_sccache", not spec["native"])),
            "stages": int(spec["stages"]),
            "last_build_job": (
                "final" if int(spec["stages"]) == 1 else f"resume-{int(spec['stages'])}"
            ),
        }
    return params


def chains_for(cfg: dict, arches: list[str]) -> dict[str, dict]:
    """Per-arch chain description: which jobs exist, in what order, on what data.

    build.yml uses this to build the `needs:` graph, because the number of
    resume stages differs per arch and a static workflow cannot express it.
    `chain` lists the job names in run order; `jobs` stays the compiler -j value.
    """
    build = cfg["build"]
    chains = {}
    for arch in arches:
        spec = enabled(cfg)[arch]
        chain = []
        if spec["bolt"]:
            # Builds llvm-bolt + merge-fdata from the pinned LLVM source; its
            # output is cached on the tarball hash, so it is usually a cache hit.
            chain.append("build-bolt")
        if spec["stages"] == 1:
            chain.append("final")
            # A native build fits one job, so that job also runs `abuild
            # package`. Packaging in a second job would mean shipping the
            # multi-gigabyte object directory through an artifact for no gain.
            packaged_in = "final"
        else:
            chain.extend(f"resume-{n}" for n in range(1, int(spec["stages"]) + 1))
            chain.append("package")
            packaged_in = "package"
        chains[arch] = dict(
            arch_params(cfg)[arch],
            chain=chain,
            stages=int(spec["stages"]),
            packaged_in=packaged_in,
            window_minutes=build["stage_window_minutes"],
            timeout_minutes=build["timeout_minutes"],
        )
    return chains


def cmd_chains(cfg: dict, arches: list[str]) -> None:
    json.dump({"arches": chains_for(cfg, arches)}, sys.stdout)


def cmd_stages(cfg: dict, arch: str) -> None:
    spec = enabled(cfg).get(arch)
    if spec is None:
        fail(f"unknown or disabled arch {arch}")
    print(spec["stages"])


def cmd_check(cfg: dict, arches: list[str]) -> None:
    """validate() already ran; report what it accepted so CI logs are readable."""
    for arch in arches:
        spec = chains_for(cfg, [arch])[arch]
        sys.stderr.write(
            f"ci-matrix: {arch}: {' -> '.join(spec['chain'])} "
            f"(packaged in {spec['packaged_in']}, {spec['stages']} stage(s), "
            f"{spec['window_minutes']} min/stage)\n")
    sys.stderr.write(f"ci-matrix: config/arches.json is valid "
                     f"({len(arches)} enabled arch(es))\n")


def resolve_arches(cfg: dict, args: list[str]) -> list[str]:
    """Arch names from argv, or every enabled arch when none were given."""
    if not args:
        return list(enabled(cfg))
    active = enabled(cfg)
    for arch in args:
        if arch not in active:
            fail(f"unknown or disabled arch: {arch}")
    return args


def main(argv: list[str]) -> int:
    if not CONFIG.is_file():
        fail(f"missing {CONFIG}")
    cfg = load()
    validate(cfg)

    cmd = argv[1] if len(argv) > 1 else "json"
    rest = argv[2:]
    if cmd == "matrix":
        cmd_matrix(cfg, resolve_arches(cfg, rest))
        print()
    elif cmd == "resume-matrix":
        cmd_resume_matrix(cfg, resolve_arches(cfg, rest))
        print()
    elif cmd == "chains":
        cmd_chains(cfg, resolve_arches(cfg, rest))
        print()
    elif cmd == "stages":
        if len(rest) != 1:
            fail("stages needs exactly one arch argument")
        cmd_stages(cfg, rest[0])
    elif cmd == "list":
        for arch in enabled(cfg):
            print(arch)
    elif cmd == "check":
        cmd_check(cfg, resolve_arches(cfg, rest))
    elif cmd == "check-workflow":
        if not rest:
            fail("check-workflow needs the path to build.yml")
        cmd_check_workflow(cfg, Path(rest[0]))
    elif cmd == "json":
        json.dump(cfg if not rest else arch_params(cfg)[resolve_arches(cfg, rest)[0]],
                  sys.stdout)
        print()
    else:
        fail(f"unknown command {cmd!r} (want matrix|resume-matrix|chains|stages"
             "|list|check|check-workflow|json)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
