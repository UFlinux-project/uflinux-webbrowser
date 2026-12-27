"""Fast checks for changes to the hosted build, including the no-PMU path."""

import contextlib
import hashlib
import io
import json
import os
import struct
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import dtlto
import pipeline
from verify import check_header


class Policy(unittest.TestCase):
    def test_native(self):
        for arch in pipeline.NATIVE:
            plan = pipeline.stages(arch)
            self.assertEqual(
                list(plan),
                [
                    "tools",
                    "prepare",
                    "generate-compile",
                    "generate-link",
                    "rust-harness",
                    "cef-pgo",
                    "use-compile",
                    "use-backend",
                    "use-link",
                    "cef-sample",
                    "cef-instrument",
                    "cef-train",
                    "cef-rewrite",
                    "rust-generate",
                    "rust-pgo",
                    "rust-use",
                    "rust-sample",
                    "rust-instrument",
                    "rust-train",
                    "rust-rewrite",
                    "package",
                ],
            )
            for component in ("cef", "rust"):
                sample = component + "-sample"
                self.assertEqual(pipeline.advance(plan, sample), component + "-rewrite")
                self.assertEqual(
                    pipeline.advance(plan, sample, instrument=True), component + "-instrument"
                )
            self.assertEqual(list(pipeline.stages(arch, cached=True, tools=True)), list(plan)[13:])

    def test_cross(self):
        for arch in ("riscv64", "ppc64le"):
            self.assertEqual(
                list(pipeline.stages(arch)),
                [
                    "prepare",
                    "plain-compile",
                    "plain-backend",
                    "plain-link",
                    "rust-plain",
                    "package",
                ],
            )
            self.assertEqual(list(pipeline.stages(arch, cached=True)), ["rust-plain", "package"])
        with self.assertRaises(ValueError):
            pipeline.stages("armv7")

    def test_cache_identity(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "ci/cef").mkdir(parents=True)
            (root / "ci/cef/scroll.html").touch()
            (root / "patches").mkdir()
            key = pipeline.fingerprint(root, b"llvm23")
            (root / "main.rs").write_text("fn main() {}")
            self.assertEqual(key, pipeline.fingerprint(root, b"llvm23"))
            self.assertNotEqual(key, pipeline.fingerprint(root, b"llvm24"))
            (root / "patches/chromium-media.patch").touch()
            self.assertNotEqual(key, pipeline.fingerprint(root, b"llvm23"))

    def test_reuse_requires_success_and_provenance(self):
        gh = pipeline.Artifacts("owner/repo")
        run = {
            "head_repository": {"full_name": gh.repo},
            "head_branch": "main",
            "path": ".github/workflows/build.yml",
            "event": "workflow_dispatch",
            "conclusion": "success",
            "id": 123,
        }
        results = {
            "artifacts": [
                {"id": 456, "workflow_run": {"id": 123}, "name": "sdk-x86_64-key", "expired": False}
            ]
        }
        for change in (
            {"event": "pull_request"},
            {"head_branch": "dev"},
            {"conclusion": "failure"},
            {"head_repository": {"full_name": "fork/repo"}},
            {},
        ):
            with patch.object(gh, "get", side_effect=[results, run | change]):
                self.assertEqual(bool(gh.cached("main", "x86_64", "key", ["sdk"])), not change)

    def test_resume_uses_latest_complete_architecture_checkpoint(self):
        gh = pipeline.Artifacts("owner/repo")
        items = {
            "state-x86_64-1-42": 1,
            "state-x86_64-2-9": 2,
            "state-x86_64-2-10": 3,
            "part-x86_64-2-11": 4,
            "state-aarch64-2-11": 5,
        }

        def download(artifact, member, path):
            path.write_text(json.dumps({"id": artifact}))

        with (
            tempfile.TemporaryDirectory() as tmp,
            patch.object(gh, "items", return_value=items),
            patch.object(gh, "download", download),
            contextlib.redirect_stdout(io.StringIO()),
        ):
            self.assertEqual(gh.checkpoint(11, "x86_64", "", Path(tmp)), {"id": 3})
            with self.assertRaises(ValueError):
                gh.checkpoint(11, "ppc64le", "", Path(tmp))

    def test_architecture(self):
        def header(machine, flags):
            h = bytearray(64)
            h[:6] = b"\x7fELF\x02\x01"
            struct.pack_into("<H", h, 18, machine)
            struct.pack_into("<I", h, 48, flags)
            return h

        for arch, machine, valid in (("ppc64le", 21, 2), ("riscv64", 243, 5)):
            check_header(header(machine, valid), arch)
            with self.assertRaises(ValueError):
                check_header(header(machine, 0), arch)
            with self.assertRaises(ValueError):
                check_header(header(62, valid), arch)

    def test_distributor(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            index = root / "module.thinlto.bc"
            index.write_bytes(b"index")
            output = root / "module.o"
            data = {
                "common": {"args": ["clang", "-O2"], "inputs": []},
                "jobs": [
                    {"args": ["-o", str(output)], "inputs": [str(index)], "outputs": [str(output)]}
                ],
            }

            def run(step, deadline=10**11, key="engine"):
                return dtlto.distribute(data, root, step, key, 2, deadline)

            with patch.object(
                dtlto.subprocess, "run", side_effect=lambda *a, **k: output.write_bytes(b"obj")
            ) as clang:
                self.assertEqual(run("backend", 0)["pending"], 1)
                self.assertEqual(run("backend")["compiled"], 1)
                self.assertEqual(run("backend")["restored"], 1)
                self.assertEqual(run("link")["restored"], 1)
                self.assertEqual(output.read_bytes(), b"obj")
                with self.assertRaises(ValueError):
                    run("link", key="wrong-engine")
                dtlto.digest.cache_clear()  # a fresh LLD invocation
                index.write_bytes(b"changed")
                with self.assertRaises(ValueError):
                    run("link")
                clang.assert_called_once()


class Handoff(unittest.TestCase):
    """Run the actual scheduler with in-memory GitHub artifacts and fake builds."""

    def test_all_stages(self):
        for arch in pipeline.ARCHES:
            with self.subTest(arch=arch), tempfile.TemporaryDirectory() as tmp:
                self.simulate(Path(tmp), arch)

    def test_cached_sdk_with_expired_tools(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.simulate(Path(tmp), "x86_64", cached=True)

    def test_corrupt_layer_stops_before_build(self):
        with (
            tempfile.TemporaryDirectory() as tmp,
            self.assertRaisesRegex(ValueError, "Invalid digest"),
        ):
            self.simulate(Path(tmp), "x86_64", cached=True, corrupt=True)

    def simulate(self, root, arch, cached=False, corrupt=False):
        control = root / "control"
        (control / "diagnostics").mkdir(parents=True)
        (control / "diagnostics/toolchain").write_text("sdk")
        output = root / "output"
        artifacts = {}
        stages = []
        restored = []

        def docker(cmd, check):
            if cmd[-1] == "restore":
                restored.append((control / "layer.tar.zst").read_text())
            elif "run" in cmd:
                self.assertEqual(cmd[:4], ["docker", "exec", "builder", "env"])
                stage = cmd[-1]
                if stage.endswith(("-backend", "-compile")) and stage not in stages:
                    (control / "repeat").touch()
                if stage.endswith("-sample"):
                    (control / "instrument").touch()
                if stage in ("plain-link", "use-link"):
                    self.assertEqual(restored.count(stage.replace("link", "compile")), 2)
                    self.assertEqual(restored.count(stage.replace("link", "backend")), 2)
                    self.assertNotIn("generate-compile", restored)
                if stage == "package":
                    if arch in pipeline.NATIVE:
                        self.assertEqual(restored, ["cef-rewrite", "rust-rewrite"])
                    else:
                        self.assertEqual(restored, ["plain-link", "rust-plain"])
                stages.append(stage)
            elif "save" in cmd:
                (control / "layer.tar.zst").write_text(stages[-1])

        class GitHub:
            def __init__(self, _):
                pass

            def cached(self, *args):
                if not cached:
                    return {}
                artifacts["sdk"] = b"cef-rewrite"
                return {"sdk": [{"run": 9, "name": "sdk", "id": "sdk"}]}

            def items(self, run):
                return {k: k for k in artifacts}

            def checkpoint(self, run, arch, name, control):
                return artifacts[name]

            def download(self, artifact, member, path):
                data = artifacts[artifact]
                (control / "sha256").write_text(hashlib.sha256(data).hexdigest())
                path.write_bytes(b"damaged" if corrupt else data)

        env = {
            "ARCH": arch,
            "RUNNER_TEMP": str(root),
            "GITHUB_RUN_ID": "11",
            "GITHUB_RUN_ATTEMPT": "1",
            "GITHUB_REPOSITORY": "test/repo",
            "GITHUB_SHA": "abcdef",
            "DEFAULT_BRANCH": "main",
            "REBUILD": "false",
            "DEADLINE": "9999999999",
            "GITHUB_OUTPUT": str(output),
            "PREVIOUS": "",
            "RESUME_RUN": "",
        }
        with (
            patch.dict(os.environ, env),
            patch.object(pipeline, "Artifacts", GitHub),
            patch.object(pipeline.sp, "run", docker),
            contextlib.redirect_stdout(io.StringIO()),
        ):
            for slot in range(1, 43):
                os.environ["SLOT"] = str(slot)
                restored.clear()
                for path in control.glob("*"):
                    if path.is_file():
                        path.unlink()
                output.write_text("")
                pipeline.main()
                result = dict(line.split("=", 1) for line in output.read_text().splitlines())
                if result["next"] == "done":
                    break
                if "layer" in result:
                    data = (control / "layer.tar.zst").read_bytes()
                    self.assertEqual(
                        hashlib.sha256(data).hexdigest(), (control / "sha256").read_text()
                    )
                    artifacts[result["layer"]] = data
                checkpoint = result["checkpoint"]
                artifacts[checkpoint] = json.loads((control / "state.json").read_text())
                os.environ["PREVIOUS"] = checkpoint
            self.assertEqual(stages[-1], "package")
            self.assertEqual(
                list(dict.fromkeys(stages)), list(pipeline.stages(arch, cached=cached))
            )
