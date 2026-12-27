"""Run one stage on a fresh runner. GitHub credentials stay on the host."""

import hashlib
import json
import os
import re
import subprocess as sp
import time
from pathlib import Path

NATIVE = ("x86_64", "aarch64")
ARCHES = (*NATIVE, "ppc64le", "riscv64")
LAYER_PATHS = {
    "tools": ["tools"],
    "source": [],  # special archive, see build.sh
    "objects": ["src/out"],
    "backend": ["backend"],
    "sdk": ["sdk"],
    "program": ["program"],
    "instrumented": ["instrumented"],
    **{f"{c}-pgo": [f"{c}.profdata"] for c in ("cef", "rust")},
    **{f"{c}-bolt": [f"{c}.fdata", f"{c}.sha256"] for c in ("cef", "rust")},
}


def stages(arch, cached=False, tools=False):
    """Ordered mapping from stage name to required layers and result layer."""
    if arch not in ARCHES:
        raise ValueError(arch)
    plan = {}

    def add(name, inputs, output):
        plan[name] = (inputs.split(), output)

    def engine(mode):
        add(mode + "-compile", "source" + (" cef-pgo" if mode == "use" else ""), "objects")
        inputs = "source objects"
        if mode != "generate":
            add(mode + "-backend", inputs, "backend")
            inputs += " backend"
        add(mode + "-link", inputs, "sdk")

    def bolt(component, image):
        add(component + "-sample", "sdk program tools", component + "-bolt")
        add(component + "-instrument", image + " tools", "instrumented")
        add(component + "-train", "sdk program tools instrumented", component + "-bolt")
        add(component + "-rewrite", image + " tools " + component + "-bolt", image)

    if arch in NATIVE and not tools:
        add("tools", "", "tools")
    if not cached:
        add("prepare", "", "source")
        if arch in NATIVE:
            engine("generate")
            add("rust-harness", "sdk", "program")
            add("cef-pgo", "sdk program", "cef-pgo")
            engine("use")
            bolt("cef", "sdk")
        else:
            engine("plain")
    if arch in NATIVE:
        add("rust-generate", "sdk", "program")
        add("rust-pgo", "sdk program", "rust-pgo")
        add("rust-use", "sdk rust-pgo", "program")
        bolt("rust", "program")
    else:
        add("rust-plain", "sdk", "program")
    add("package", "sdk program", None)
    return plan


def advance(plan, stage, repeat=False, instrument=False):
    if repeat:
        if not stage.endswith(("-compile", "-backend")):
            raise ValueError("Invalid repeat")
        return stage
    if stage.endswith("-sample") and not instrument:
        return stage.replace("-sample", "-rewrite")
    names = list(plan) + ["done"]
    return names[names.index(stage) + 1]


def fingerprint(root, toolchain):
    # The Rust harness is built from the current revision when training CEF.
    # App-only changes intentionally reuse CEF, never Rust objects or profiles.
    digest = hashlib.sha256(toolchain)
    files = [
        *root.glob("patches/*.patch"),
        *root.glob("ci/cef/*.sh"),
        *root.glob("ci/cef/*.py"),
        root / "ci/cef/scroll.html",
    ]
    for path in sorted(files):
        if path.name.startswith(("test_", "test-")) or path.name in (
            "rust.sh",
            "package.py",
            "package.sh",
            "smoke.sh",
        ):
            continue
        digest.update(str(path.relative_to(root)).encode() + b"\0")
        digest.update(hashlib.sha256(path.read_bytes()).digest())
    return digest.hexdigest()


class Artifacts:
    def __init__(self, repo):
        self.api = f"repos/{repo}/actions"
        self.repo = repo

    def get(self, path):
        return json.loads(sp.check_output(["gh", "api", f"{self.api}/{path}"]))

    def items(self, run):
        pages = json.loads(
            sp.check_output(
                [
                    "gh",
                    "api",
                    "--paginate",
                    "--slurp",
                    f"{self.api}/runs/{int(run)}/artifacts?per_page=100",
                ]
            )
        )
        return {a["name"]: a["id"] for page in pages for a in page["artifacts"] if not a["expired"]}

    def trusted(self, run, branch):
        return (
            run["event"] == "workflow_dispatch"
            and run["head_repository"]["full_name"] == self.repo
            and run["path"] == ".github/workflows/build.yml"
            and run["head_branch"] == branch
        )

    def cached(self, branch, arch, key, required):
        if not required:
            return {}
        result = {}
        # Query the repository artifact index by exact cache key, then verify
        # provenance against the parent run, including successful completion.
        for kind in required:
            name = f"{kind}-{arch}-{key}"
            for a in self.get(f"artifacts?name={name}&per_page=100")["artifacts"]:
                if a["expired"] or a["name"] != name:
                    continue
                run = self.get("runs/" + str(a["workflow_run"]["id"]))
                if self.trusted(run, branch) and run["conclusion"] == "success":
                    result[kind] = [{"id": a["id"], "run": run["id"], "name": name}]
                    break
        return result

    def download(self, artifact_id, member, output):
        # Stream the outer zip to avoid a second copy of Chromium on disk.
        with sp.Popen(
            ["gh", "api", f"{self.api}/artifacts/{int(artifact_id)}/zip"], stdout=sp.PIPE
        ) as stream:
            if member == "layer.tar.zst":
                sp.run(
                    ["bsdtar", "-xf", "-", "-C", output.parent, member, "sha256"],
                    stdin=stream.stdout,
                    check=True,
                )
            else:
                with output.open("wb") as file:
                    sp.run(
                        ["bsdtar", "-xOf", "-", member],
                        stdin=stream.stdout,
                        stdout=file,
                        check=True,
                    )
            if stream.wait():
                raise RuntimeError(f"Download failed for {artifact_id}")

    def checkpoint(self, run, arch, name, control):
        items = self.items(run)
        if not name:
            pattern = rf"state-{arch}-(\d+)-(\d+)"
            candidates = [
                (tuple(map(int, match.groups())), n)
                for n in items
                if (match := re.fullmatch(pattern, n))
            ]
            if not candidates:
                raise ValueError(f"No live checkpoint for {arch} in run {run}")
            name = max(candidates)[1]
        print(f"Restoring {name} from {run}", flush=True)
        path = control / "previous.json"
        self.download(items[name], "state.json", path)
        return json.loads(path.read_text())


def sha256(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def output(**values):
    with open(os.environ["GITHUB_OUTPUT"], "a") as out:
        for k, v in values.items():
            print(f"{k}={v}", file=out)


def main():
    env = os.environ
    arch = env["ARCH"]
    if arch not in ARCHES:
        raise ValueError(arch)
    control = Path(env["RUNNER_TEMP"]) / "control"
    run = int(env["GITHUB_RUN_ID"])
    suffix = f"{arch}-{int(env['GITHUB_RUN_ATTEMPT'])}-{int(env['SLOT'])}"
    gh = Artifacts(env["GITHUB_REPOSITORY"])
    key = fingerprint(Path.cwd(), (control / "diagnostics/toolchain").read_bytes())
    identity = {"key": key, "arch": arch, "commit": env["GITHUB_SHA"]}
    docker = ["docker", "exec", "builder"]
    script = ["bash", "/repo/ci/cef/build.sh"]
    layer = control / "layer.tar.zst"
    previous = env.get("PREVIOUS")
    resume = env.get("RESUME_RUN")
    if previous or resume:
        origin = run if previous else int(resume)
        if origin != run:
            info = gh.get(f"runs/{origin}")
            if (
                not gh.trusted(info, env["GITHUB_REF_NAME"])
                or info["head_sha"] != identity["commit"]
            ):
                raise ValueError("Resume requires the same workflow, repository, branch and commit")
        state = gh.checkpoint(origin, arch, previous, control)
        if any(state[k] != v for k, v in identity.items()):
            raise ValueError("Source, target or toolchain changed since checkpoint")
        stage, layers = state["next"], state["layers"]
    else:
        required = ["tools"] if arch in NATIVE else []
        if env["REBUILD"] != "true":
            required.append("sdk")
        layers = gh.cached(env["DEFAULT_BRANCH"], arch, key, required)
        stage = next(iter(stages(arch, "sdk" in layers, "tools" in layers)))
    # A reusable SDK can outlive its corresponding BOLT tool artifact.
    # After rebuilding only tools, jump directly to the Rust stages.
    plan = stages(arch, cached=stage == "tools" and "sdk" in layers)
    inputs, result = plan[stage]
    print(f"::notice::{arch} {stage} (SDK key {key})", flush=True)
    (control / "diagnostics/stage.json").write_text(
        json.dumps({**identity, "stage": stage, "inputs": layers})
    )
    if result in ("objects", "backend") and result in layers:
        inputs.append(result)
    listings = {}
    for kind in inputs:
        for ref in layers[kind]:
            origin, name = ref["run"], ref["name"]
            if origin not in listings:
                listings[origin] = gh.items(origin)
            artifact = listings[origin][name]
            if ref.get("id", artifact) != artifact:
                raise ValueError("Artifact replaced")
            print(f"Restoring {kind} from run {origin}, artifact {artifact}", flush=True)
            gh.download(artifact, "layer.tar.zst", layer)
            if "sha256" not in ref:
                # The only artifacts entering without a local checkpoint are
                # cache hits. Digest and layer share one immutable Actions zip.
                ref["sha256"] = (control / "sha256").read_text().strip()
            if sha256(layer) != ref["sha256"]:
                raise ValueError(f"Invalid digest for {name}")
            sp.run(docker + script + ["restore"], check=True)
            layer.unlink()
    if "sdk" in inputs and stage != "rust-harness" and not stage.startswith("cef-"):
        sp.run(docker + ["python3", "/repo/ci/cef/sdk.py", "verify", key, arch], check=True)

    deadline = int(env["DEADLINE"])
    if deadline < time.time() + 60:
        raise RuntimeError("Restore exhausted the build budget")
    if stage.endswith(("-pgo", "-sample", "-train")):
        # Keep the browser workload reproducible. The fixture server uses
        # loopback and artifact transfers run on the host.
        sp.run(["docker", "network", "disconnect", "bridge", "builder"], check=True)
    sp.run(
        docker
        + ["-e", f"ENGINE_KEY={key}", "-e", f"DEADLINE={deadline}"]
        + script
        + ["run", stage],
        check=True,
    )
    instrument = (control / "instrument").exists()
    next_stage = advance(plan, stage, (control / "repeat").exists(), instrument)
    output(next=next_stage)
    if next_stage == "done":
        return
    if stage.endswith("-link"):
        layers.pop("objects")
        layers.pop("backend", None)
    if not instrument:
        final_sdk = stage in ("plain-link", "cef-rewrite")
        if final_sdk:
            sp.run(docker + ["python3", "/repo/ci/cef/sdk.py", "record", key, arch], check=True)
        reusable = final_sdk or result == "tools"
        name = f"{result}-{arch}-{key}" if reusable else f"part-{suffix}"
        sp.run(docker + script + ["save", result, *LAYER_PATHS[result]], check=True)
        digest = sha256(layer)
        (control / "sha256").write_text(digest)
        output(layer=name, retention=30 if reusable else 14)
        if result not in ("objects", "backend"):
            layers[result] = []
        layers.setdefault(result, []).append({"name": name, "run": run, "sha256": digest})
    # Drop references that later stages won't need, including spent profiles.
    future = list(plan)[list(plan).index(next_stage) :]
    needed = {kind for s in future for kind in plan[s][0]}
    state = dict(
        **identity, next=next_stage, layers={k: v for k, v in layers.items() if k in needed}
    )
    (control / "state.json").write_text(json.dumps(state, indent=2))
    output(checkpoint=f"state-{suffix}")


if __name__ == "__main__":
    main()
