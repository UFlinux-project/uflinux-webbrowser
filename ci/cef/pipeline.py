"""Run one build job or one worker in a parallel stage. GitHub credentials stay on the host."""

import hashlib
import json
import os
import re
import subprocess as sp
import tempfile
import time
from pathlib import Path

NATIVE = ("x86_64", "aarch64")
ARCHES = (*NATIVE, "ppc64le", "riscv64")
WORKERS = 4
PARALLEL = ("-shard", "-backend")
CROSS_FIXES = {
    "riscv64": [("bash", "riscv-cpuinfo.sh")],
    "ppc64le": [("python3", "power_xnnpack.py"), ("python3", "power_vpx.py")],
}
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


def stages(arch, cached=False):
    """Ordered mapping from stage name to required layers and result layer."""
    if arch not in ARCHES:
        raise ValueError(arch)
    plan = {}

    def add(name, inputs, output):
        plan[name] = (inputs.split(), output)

    def engine(mode):
        add(mode + "-shared", "source" + (" cef-pgo" if mode == "use" else ""), "objects")
        add(mode + "-shard", "source objects", "objects")
        add(mode + "-compile", "source objects", "objects")
        inputs = "source objects"
        if mode != "generate":
            add(mode + "-backend", inputs, "backend")
            inputs += " backend"
        add(mode + "-link", inputs, "sdk")

    def bolt(component, image):
        inputs = "sdk program tools" + (" cef-pgo" if component == "cef" else "")
        add(component + "-sample", inputs, component + "-bolt")
        add(component + "-instrument", image + " tools", "instrumented")
        add(component + "-train", "sdk program tools instrumented", component + "-bolt")
        add(
            component + "-rewrite",
            ("sdk program" if component == "rust" else image) + " tools " + component + "-bolt",
            image,
        )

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
        if not stage.endswith(("-shared", "-compile", *PARALLEL)):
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


def resume_id(value, arch):
    """Allow one run ID or a JSON map when architectures finished in different runs."""
    selection = json.loads(value)
    if isinstance(selection, dict):
        if selection.keys() - set(ARCHES) or arch not in selection:
            raise ValueError(f"Invalid resume_run selection for {arch}")
        selection = selection[arch]
    if type(selection) is not int or selection <= 0:
        raise ValueError(f"Invalid resume_run ID for {arch}")
    return selection


def check_resume_update(base, head, arch):
    """Return whether the native training link must be replayed."""
    if not all(re.fullmatch(r"[a-f0-9]{40}", sha) for sha in (base, head)):
        raise ValueError("Invalid checkpoint revision")
    # Actions checks out only HEAD. Compare both complete trees, including
    # deletions and renames, rather than a paginated list of changed files.
    sp.run(["git", "fetch", "--no-tags", "--depth=1", "origin", base], check=True)
    diff = sp.check_output(["git", "diff", "--no-renames", "--name-only", "-z", base, head])
    training = {
        "ci/cef/pgo-link.sh",
        "ci/cef/merge-profile.sh",
        "patches/cef-pgo-shutdown.patch",
    }
    allowed = training | {
        "aports/uflinux-webbrowser/APKBUILD",
        "ci/cef/pipeline.py",
        "ci/cef/dtlto.py",
        *("ci/cef/" + script for fixes in CROSS_FIXES.values() for _, script in fixes),
        "ci/cef/verify.py",
        "ci/cef/package.py",
        "ci/cef/smoke.sh",
        "ci/cef/package.sh",
        "crates/browser-engine/src/runtime.rs",
        "ci/cef/profile.sh",
        "ci/cef/test_pipeline.py",
        "ci/cef/test-thinlto.sh",
        "ci/cef/README.md",
    }
    changed = set(os.fsdecode(diff).split("\0")) - {""}
    if changed - allowed:
        raise ValueError("Build inputs changed. Start a fresh run.")
    return arch in NATIVE and bool(changed & training)


def check_link_checkpoint(state, arch, training_link):
    # A completed link can feed the next operation without repeating ThinLTO.
    # A training fix still requires going back to the training link.
    if not training_link:
        completed = ("use-link", "cef-sample") if arch in NATIVE else ("plain-link", "rust-plain")
        if arch in NATIVE and state["next"] == "rust-rewrite" and state["stage"] in (
            "rust-train", "rust-sample"
        ):
            completed = (state["stage"], "rust-rewrite")
        if (state["stage"], state["next"]) == completed:
            for kind in stages(arch)[state["next"]][0]:
                if len(state["layers"].get(kind, [])) != 1:
                    raise ValueError(f"Missing completed link input: {kind}")
            return
    # Cross builds never consume the native training patches or profiles.
    phase = "use" if arch in NATIVE else "plain"
    if training_link:
        phase = "generate"
    previous = "compile" if training_link else "backend"
    if state["stage"] != f"{phase}-{previous}" or state["next"] != f"{phase}-link":
        raise ValueError(f"Expected a completed {phase}-{previous} checkpoint for {arch}")
    if not training_link:
        workers = {
            part["worker"]
            for part in state["layers"]["backend"]
            if part["stage"] == state["stage"]
        }
        if workers != set(range(WORKERS)):
            raise ValueError("Missing ThinLTO backend workers")


def restart_rust(state):
    """Reuse only a completed native CEF SDK and tools after application changes."""
    if state["stage"] != "cef-rewrite" and state["stage"] not in (
        "rust-generate", "rust-pgo", "rust-use", "rust-sample", "rust-train"
    ):
        raise ValueError("Expected a completed native CEF SDK")
    layers = state["layers"]
    for kind in ("sdk", "tools"):
        if len(layers.get(kind, [])) != 1:
            raise ValueError(f"Missing Rust build input: {kind}")
    layers["sdk"][0].setdefault("sdk_key", state["key"])
    state["layers"] = {kind: layers[kind] for kind in ("sdk", "tools")}
    state["next"] = "rust-generate"


def original_fingerprint(base, toolchain):
    with tempfile.TemporaryDirectory() as tmp:
        files = sp.check_output(["git", "archive", base, "ci/cef", "patches"])
        sp.run(["tar", "-xf", "-", "-C", tmp], input=files, check=True)
        return fingerprint(Path(tmp), toolchain)


class Artifacts:
    def __init__(self, repo):
        self.api = f"repos/{repo}/actions"
        self.repo = repo
        self.listings = {}

    def get(self, path):
        return json.loads(sp.check_output(["gh", "api", f"{self.api}/{path}"]))

    def items(self, run):
        if run in self.listings:
            return self.listings[run]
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
        self.listings[run] = {
            a["name"]: a["id"] for page in pages for a in page["artifacts"] if not a["expired"]
        }
        return self.listings[run]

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

    def restore_profile_ref(self, state, branch, control):
        """Recover the PGO layer dropped by older builds after use-shared."""
        layers = state["layers"]
        if state["next"] != "cef-sample" or "cef-pgo" in layers:
            return
        arch = state["arch"]
        program, = layers["program"]
        run = program["run"]
        info = self.get(f"runs/{run}")
        if not self.trusted(info, branch):
            raise ValueError("Untrusted CEF profile run")
        # The training job immediately follows rust-harness. A failed job
        # may have retried under a later attempt number in the same slot.
        match = re.fullmatch(rf"part-{arch}-\d+-(\d+)-0of1", program["name"])
        if not match:
            raise ValueError("Unexpected CEF harness layer")
        slot = int(match[1]) + 1
        items = self.items(run)
        path = control / "training.json"
        for name in items:
            if not re.fullmatch(rf"state-{arch}-\d+-{slot}-0of1", name):
                continue
            self.download(items[name], "state.json", path)
            saved = json.loads(path.read_text())
            if (saved["arch"] == arch and saved["commit"] == info["head_sha"]
                    and saved["snapshot"] == state["snapshot"] and saved["stage"] == "cef-pgo"
                    and saved["next"] == "use-shared" and saved["layers"]["program"] == [program]):
                profile, = saved["layers"]["cef-pgo"]
                if profile["run"] == run and profile["name"] == name.replace("state-", "part-", 1):
                    layers["cef-pgo"] = [profile]
                    return
        raise ValueError("Missing matching CEF training checkpoint")

    def checkpoint(self, run, arch, previous, control, *, training_link=False):
        items = self.items(run)
        if previous:
            # Explicit names survive "re-run failed jobs", where successful
            # siblings can belong to different attempts of the same matrix.
            names = [previous[f"state{i}"] for i in range(int(previous["width"]))]
        else:
            groups = {}
            pattern = rf"state-{arch}-(\d+)-(\d+)-(\d+)of(\d+)"
            for name in items:
                if match := re.fullmatch(pattern, name):
                    attempt, slot, worker, width = map(int, match.groups())
                    groups.setdefault((attempt, slot, width), {})[worker] = name
            complete = [k for k, group in groups.items() if set(group) == set(range(k[2]))]
            if not complete:
                raise ValueError(f"No complete checkpoint for {arch} in run {run}")
            if training_link:
                # The linked training library and harness predate the fix.
                # Find the complete frontend checkpoint even after retries.
                for key in sorted(complete, reverse=True):
                    if key[2] != 1:
                        continue
                    name = groups[key][0]
                    path = control / "previous.json"
                    self.download(items[name], "state.json", path)
                    state = json.loads(path.read_text())
                    if state["stage"] == "generate-compile" and state["next"] == "generate-link":
                        print(f"Restoring training objects from {name}", flush=True)
                        return merge([state])
                raise ValueError("No complete CEF training compile checkpoint")
            group = groups[max(complete)]
            names = [group[i] for i in range(len(group))]
        states = []
        for name in names:
            print(f"Restoring {name} from {run}", flush=True)
            path = control / "previous.json"
            self.download(items[name], "state.json", path)
            states.append(json.loads(path.read_text()))
        return merge(states)


def merge(states):
    """Only combine complete, identically sourced sets of immutable outputs."""
    first = states[0]
    width = len(states)
    stage = first.get("stage", "")
    parallel = stage.endswith(PARALLEL)
    active = first.get("active", list(range(width)))
    if (
        len(active) != width
        or active != sorted(set(active))
        or not set(active) <= set(range(WORKERS))
    ):
        raise ValueError("Incomplete worker set")
    for worker, state in zip(active, states):
        if (state["worker"], state["width"]) != (worker, width) or any(
            state[k] != first[k] for k in ("key", "arch", "commit", "snapshot")
        ):
            raise ValueError("Mismatched build workers")
    if not parallel:
        if width == 2 and states[1]["stage"] == "tools":
            first["layers"]["tools"] = states[1]["layers"]["tools"]
        elif width != 1:
            raise ValueError("Unexpected parallel stage")
        return first
    plan = stages(first["arch"])
    result = plan[stage][1]
    normal = advance(plan, stage)
    parts, pending = [], []
    for worker, state in zip(active, states):
        if (
            state["stage"] != stage
            or state["active"] != active
            or state["layers"] != first["layers"]
        ):
            raise ValueError("Workers used different build inputs")
        if state["next"] == stage:
            pending.append(worker)
        elif state["next"] != normal:
            raise ValueError("Invalid worker transition")
        part = state["part"]
        if part["stage"] != stage or part["worker"] != worker:
            raise ValueError("Invalid worker artifact")
        parts.append(part)
    first["layers"].setdefault(result, []).extend(parts)
    first["next"] = stage if pending else normal
    first["pending"] = pending
    return first


def sha256(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def output(**values):
    with open(os.environ["GITHUB_OUTPUT"], "a") as out:
        for k, v in values.items():
            print(f"{k}={v}", file=out)


def start_builder(gh, control, snapshot):
    """Only import the exact root filesystem recorded by the toolchain job."""
    if not snapshot or not snapshot.get("id") or not snapshot.get("sha256"):
        raise ValueError("Missing toolchain snapshot. Start a fresh build without resume_run.")
    archive = control / "toolchain.tar.zst"
    print(f"Restoring toolchain artifact {snapshot['id']}", flush=True)
    gh.download(snapshot["id"], archive.name, archive)
    if sha256(archive) != snapshot["sha256"]:
        raise ValueError("Invalid digest for toolchain snapshot")
    sp.run(["bash", "ci/cef/start.sh"], check=True)


def main():
    env = os.environ
    arch = env["ARCH"]
    if arch not in ARCHES:
        raise ValueError(arch)
    control = Path(env["RUNNER_TEMP"]) / "control"
    run = int(env["GITHUB_RUN_ID"])
    worker = int(env["SHARD"])
    index = int(env["INDEX"])
    width = int(env["WIDTH"])
    slot = int(env["SLOT"])
    suffix = f"{arch}-{int(env['GITHUB_RUN_ATTEMPT'])}-{slot}-{index}of{width}"
    gh = Artifacts(env["GITHUB_REPOSITORY"])
    identity = {"arch": arch, "commit": env["GITHUB_SHA"]}
    docker = ["docker", "exec", "builder"]
    script = ["bash", "/repo/ci/cef/build.sh"]
    layer = control / "layer.tar.zst"
    previous = json.loads(env.get("PREVIOUS") or "{}")
    resume = env.get("RESUME_RUN")
    base = identity["commit"]
    training_link = False
    state = None
    pending = []
    plan = stages(arch)
    if previous or resume:
        origin = run if previous else resume_id(resume, arch)
        if origin != run:
            info = gh.get(f"runs/{origin}")
            if not gh.trusted(info, env["GITHUB_REF_NAME"]):
                raise ValueError("Resume requires the same workflow, repository and branch")
            base = info["head_sha"]
            if base != identity["commit"]:
                training_link = check_resume_update(base, identity["commit"], arch)
        state = gh.checkpoint(origin, arch, previous, control, training_link=training_link)
        if state["commit"] != base or state["arch"] != arch:
            raise ValueError("Source or target changed since checkpoint")
        gh.restore_profile_ref(state, env["GITHUB_REF_NAME"], control)
        if base != identity["commit"]:
            if (arch in NATIVE and not training_link and state["next"].startswith("rust-")
                    and sp.check_output(["git", "diff", "--name-only", base, identity["commit"],
                                         "--", "crates/browser-engine/src/runtime.rs"])):
                restart_rust(state)
            else:
                check_link_checkpoint(state, arch, training_link)
            if state["next"] == "rust-rewrite":
                # Keep the original application, SDK and BOLT profile together.
                sp.run(["git", "diff", "--quiet", base, identity["commit"], "--", ".",
                        ":!aports/uflinux-webbrowser/APKBUILD", ":!ci/cef/pipeline.py",
                        ":!ci/cef/test_pipeline.py", ":!ci/cef/package.py", ":!ci/cef/smoke.sh",
                        ":!ci/cef/package.sh"],
                       check=True)
            if state["next"] == "rust-plain":
                # Never bypass a change to this target's link repair.
                repairs = ["ci/cef/" + script for _, script in CROSS_FIXES[arch]]
                sp.run(["git", "diff", "--quiet", base, identity["commit"], "--", *repairs], check=True)

    # A resumed run keeps the original artifact, even across subsequent resumes.
    snapshot = state.get("snapshot") if state else json.loads(env["SNAPSHOT"])
    start_builder(gh, control, snapshot)
    inventory = (control / "diagnostics/toolchain").read_bytes()
    key = fingerprint(Path.cwd(), inventory)
    identity.update(key=key, snapshot=snapshot)
    if state:
        expected = key if base == identity["commit"] else original_fingerprint(base, inventory)
        if state["key"] != expected:
            raise ValueError(f"Toolchain changed after restore: expected {state['key']}, got {expected}")
        stage, layers = state["next"], state["layers"]
        pending = state.get("pending", [])
    elif arch in NATIVE and worker == 1:
        stage = "tools"
        layers = gh.cached(env["DEFAULT_BRANCH"], arch, key, ["tools"])
    else:
        required = [] if env["REBUILD"] == "true" else ["sdk"]
        layers = gh.cached(env["DEFAULT_BRANCH"], arch, key, required)
        stage = next(iter(stages(arch, cached="sdk" in layers)))

    parallel = stage.endswith(PARALLEL)
    record = dict(**identity, stage=stage, worker=worker, width=width, layers=layers)
    print(
        f"::notice::{arch} {stage} shard {worker}, job {index + 1}/{width} (SDK key {key})",
        flush=True,
    )
    (control / "diagnostics/stage.json").write_text(json.dumps(record))

    def commit(next_stage):
        # Matrix positions are contiguous even when only shard 2 needs a retry.
        if index == 0:
            output(next=next_stage, width=width)
        if next_stage == "done":
            return
        if next_stage.endswith(PARALLEL):
            requested = [worker] if "active" in record else pending or range(WORKERS)
            output(parallel_stage=next_stage, **{f"work{i}": i for i in requested})
        record["next"] = next_stage
        (control / "state.json").write_text(json.dumps(record))
        output(checkpoint=f"state-{suffix}", **{f"state{index}": f"state-{suffix}"})

    if parallel and width == 1 and resume and not previous:
        # A manual resume always starts with a single job to discover the stage.
        record["stage"] = "resume"
        record["pending"] = pending
        return commit(stage)
    if parallel:
        active = pending or list(range(WORKERS))
        if width != len(active) or worker != active[index]:
            raise ValueError("Unexpected worker assignment")
        record["active"] = active
    elif width != (2 if arch in NATIVE and not previous and not resume else 1):
        raise ValueError("Unexpected worker count for stage")
    if stage == "tools":
        if "tools" in layers:
            return commit("ready")
        inputs, result = [], "tools"
    else:
        inputs, result = plan[stage]
        if result in ("objects", "backend") and result in layers and result not in inputs:
            inputs = [*inputs, result]

    for kind in inputs:
        for ref in layers[kind]:
            if parallel and ref.get("stage") == stage and ref["worker"] != worker:
                continue
            origin, name = ref["run"], ref["name"]
            artifact = gh.items(origin)[name]
            if ref.get("id", artifact) != artifact:
                raise ValueError("Artifact replaced")
            print(f"Restoring {kind} from run {origin}, artifact {artifact}", flush=True)
            gh.download(artifact, "layer.tar.zst", layer)
            if "sha256" not in ref:
                ref["sha256"] = (control / "sha256").read_text().strip()
            if sha256(layer) != ref["sha256"]:
                raise ValueError(f"Invalid digest for {name}")
            sp.run(docker + script + ["restore"], check=True)
            layer.unlink()
    if "sdk" in inputs and stage != "rust-harness" and not stage.startswith("cef-"):
        # A completed SDK still carries its original verified manifest.
        sdk_key = state["key"] if state and stage in ("rust-plain", "rust-rewrite") else key
        sdk_key = layers["sdk"][0].get("sdk_key", sdk_key)
        sp.run(docker + ["python3", "/repo/ci/cef/sdk.py", "verify", sdk_key, arch], check=True)

    deadline = int(env["DEADLINE"])

    def execute(name):
        if deadline < time.time() + 60:
            raise RuntimeError("Restore exhausted the build budget")
        # Backends are keyed by the verified build that produced the objects.
        # All new checkpoints and SDK manifests use the current fingerprint.
        context = state["key"] if name in ("plain-link", "use-link") else key
        # Stop a stuck shutdown before the Actions timeout destroys diagnostics.
        limit = []
        if name.endswith(("-pgo", "-sample", "-train")):
            limit = ["timeout", "-k", "30", "3600"]
        sp.run(
            docker
            + [
                "env",
                f"ENGINE_KEY={context}",
                f"DEADLINE={deadline}",
                f"SHARD={worker}",
                f"WORKERS={WORKERS}",
            ]
            + limit
            + script
            + ["run", name],
            check=True,
        )

    if stage.endswith(("-pgo", "-sample", "-train")):
        sp.run(["docker", "network", "disconnect", "bridge", "builder"], check=True)
    if stage == "generate-link":
        sp.run(docker + ["bash", "/repo/ci/cef/pgo-link.sh"], check=True)
    def cross_fixes(action):
        for interpreter, filename in CROSS_FIXES.get(arch, []):
            sp.run(docker + [interpreter, "/repo/ci/cef/" + filename, action], check=True)

    if stage == "plain-link":
        cross_fixes("link")
    execute(stage)
    if stage == "prepare":
        cross_fixes("prepare")
    if stage.endswith("-sample") and (control / "instrument").exists():
        # No PMU on the runner. Instrument the already restored binary, then
        # train it in a fresh job, separate from both instrumentation and rewrite.
        stage = advance(plan, stage, instrument=True)
        result = plan[stage][1]
        execute(stage)
    if stage in ("rust-plain", "rust-rewrite"):
        # Package the just-built program before discarding the runner.
        execute("package")
        return commit("done")

    next_stage = (
        "ready" if stage == "tools" else advance(plan, stage, (control / "repeat").exists())
    )
    if stage.endswith("-link"):
        layers.pop("objects")
        layers.pop("backend", None)
    final_sdk = stage in ("plain-link", "cef-rewrite")
    if final_sdk:
        sp.run(docker + ["python3", "/repo/ci/cef/sdk.py", "record", key, arch], check=True)
    reusable = final_sdk or result == "tools"
    name = f"{result}-{arch}-{key}" if reusable else f"part-{suffix}"
    if stage.endswith("-shard"):
        sp.run(docker + ["env", f"SHARD={worker}"] + script + ["save", "shard"], check=True)
    else:
        sp.run(docker + script + ["save", result, *LAYER_PATHS[result]], check=True)
    digest = sha256(layer)
    (control / "sha256").write_text(digest)
    output(layer=name, retention=30 if reusable else 14)
    part = {"name": name, "run": run, "sha256": digest}
    if parallel:
        record["part"] = dict(part, stage=stage, worker=worker)
    elif stage == "tools":
        layers["tools"] = [part]
    else:
        if result not in ("objects", "backend"):
            layers[result] = []
        layers.setdefault(result, []).append(part)
        # Keep only layers consumed after this job.
        future = list(plan)[list(plan).index(next_stage) :]
        needed = {kind for s in future for kind in plan[s][0]}
        record["layers"] = {k: v for k, v in layers.items() if k in needed}
    commit(next_stage)


if __name__ == "__main__":
    main()
