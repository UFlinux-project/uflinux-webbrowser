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

import browser_sandbox
import dtlto
import pipeline
import power_xnnpack
import power_vpx
import sdk
import shards
import verify
from verify import check_header


class InstalledLibraries(unittest.TestCase):
    def test_private_runpath_is_relative_to_target_root(self):
        root = Path("/target")
        lib = root / "usr/lib/libpulse.so.0"
        dynamic = """(NEEDED) Shared library: [libpulsecommon-17.0.so]
        (RPATH) Library rpath: [/old]
        (RUNPATH) Library runpath: [/usr/lib/pulseaudio:$ORIGIN/../local:relative::/../../lib]"""
        with patch.object(verify.sp, "check_output", return_value=dynamic), \
             patch.object(Path, "open", return_value=io.BytesIO(b"header")), \
             patch.object(verify, "check_header"):
            needed, value = verify.elf_info(lib, "riscv64")
        self.assertEqual(needed, ["libpulsecommon-17.0.so"])
        self.assertEqual(list(verify.runpaths(root, lib, value)), [
            root / "usr/lib/pulseaudio", root / "usr/local", root / "lib",
        ])


class BrowserSandbox(unittest.TestCase):
    def test_only_chromium_namespace_calls_are_added(self):
        baseline = {
            "defaultAction": "SCMP_ACT_ERRNO",
            "syscalls": [{"names": ["read"], "action": "SCMP_ACT_ALLOW"}],
        }
        raw = json.dumps(baseline).encode()
        with patch.object(browser_sandbox, "SHA256", hashlib.sha256(raw).hexdigest()):
            with self.assertRaisesRegex(ValueError, "Unexpected Moby"):
                browser_sandbox.browser_profile(raw + b" ")
            actual = browser_sandbox.browser_profile(raw)
        # Exact argument matches on Linux x86_64 and aarch64, including SIGCHLD.
        for name, value in (
            ("clone", 0x10000011),
            ("unshare", 0x10000000),
            ("clone", 0x70000011),
            ("clone", 0x20000011),
        ):
            actual["syscalls"].remove(
                {
                    "names": [name],
                    "action": "SCMP_ACT_ALLOW",
                    "args": [{"index": 0, "op": "SCMP_CMP_EQ", "value": value}],
                }
            )
        self.assertEqual(actual, baseline)

    def test_native_training_and_package_jobs_only(self):
        browser_jobs = {
            "cef-pgo",
            "cef-sample",
            "cef-train",
            "rust-pgo",
            "rust-sample",
            "rust-train",
            "rust-rewrite",
            "package",
        }
        for arch in pipeline.ARCHES:
            env = {"ARCH": arch}
            self.assertFalse(browser_sandbox.runs_browser(env))
            env["RESUME_RUN"] = "1234"
            self.assertEqual(browser_sandbox.runs_browser(env), arch in pipeline.NATIVE)
            for stage in pipeline.stages(arch):
                with self.subTest(arch=arch, stage=stage):
                    env["PREVIOUS"] = json.dumps({"next": stage})
                    self.assertEqual(
                        browser_sandbox.runs_browser(env),
                        arch in pipeline.NATIVE and stage in browser_jobs,
                    )


class Policy(unittest.TestCase):
    def test_native(self):
        for arch in pipeline.NATIVE:
            plan = pipeline.stages(arch)
            self.assertEqual(
                list(plan),
                [
                    "prepare",
                    "generate-shared",
                    "generate-shard",
                    "generate-compile",
                    "generate-link",
                    "rust-harness",
                    "cef-pgo",
                    "use-shared",
                    "use-shard",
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
            self.assertEqual(list(pipeline.stages(arch, cached=True)), list(plan)[16:])

    def test_cross(self):
        for arch in ("riscv64", "ppc64le"):
            self.assertEqual(
                list(pipeline.stages(arch)),
                [
                    "prepare",
                    "plain-shared",
                    "plain-shard",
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

    def test_missing_or_damaged_snapshot_never_starts_docker(self):
        image = b"musl-1.2.6-r7"
        snapshot = {"id": "456", "sha256": hashlib.sha256(image).hexdigest()}
        gh = pipeline.Artifacts("owner/repo")

        def download(artifact, member, path):
            self.assertEqual((artifact, member), ("456", "toolchain.tar.zst"))
            path.write_bytes(b"musl-1.2.6-r9")

        with (
            tempfile.TemporaryDirectory() as tmp,
            patch.object(gh, "download", download),
            patch.object(pipeline.sp, "run") as run,
            contextlib.redirect_stdout(io.StringIO()),
        ):
            with self.assertRaisesRegex(ValueError, "Missing toolchain"):
                pipeline.start_builder(gh, Path(tmp), {})
            with self.assertRaisesRegex(ValueError, "Invalid digest"):
                pipeline.start_builder(gh, Path(tmp), snapshot)
            run.assert_not_called()

    def test_sdk_requires_blink_shared_library_tls(self):
        flag = "blink_heap_inside_shared_library"
        for arch in pipeline.ARCHES:
            phase = 2 if arch in pipeline.NATIVE else 0
            args = "use_vaapi = true\nuse_v4l2_codec = true\nuse_thin_lto = true\n"
            args += "thin_lto_enable_optimizations = true\n"
            args += f"chrome_pgo_phase = {phase}\n"
            if arch in pipeline.NATIVE:
                args += 'pgo_data_path = "//out/cef.profdata"\n'
            for option in ("", f"{flag} = false"):
                with (
                    self.subTest(arch=arch, option=option),
                    self.assertRaisesRegex(ValueError, flag),
                ):
                    sdk.validate_gn(args + option, arch)
            sdk.validate_gn(args + f"{flag} = true\n", arch)

    def test_sdk_optimization_evidence(self):
        for arch in pipeline.ARCHES:
            with self.subTest(arch=arch), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                native = arch in pipeline.NATIVE
                phase = "use" if native else "plain"
                gn = (
                    "blink_heap_inside_shared_library = true\n"
                    "use_vaapi = true\nuse_v4l2_codec = true\nuse_thin_lto = true\n"
                    "thin_lto_enable_optimizations = true\n"
                    f"chrome_pgo_phase = {2 if native else 0}\n"
                )
                target = sdk.triple(arch)
                link = [
                    "--target=" + target,
                    "-flto=thin",
                    "-Wl,--lto-O2",
                    "-Wl,-mllvm,-import-instr-limit=30",
                    "-fthinlto-distributor=/repo/ci/cef/dtlto.py",
                ]
                if native:
                    with self.assertRaisesRegex(ValueError, "pgo_data_path"):
                        sdk.validate_gn(gn, arch)
                    gn += 'pgo_data_path = "//out/cef.profdata"\n'
                    link += ["-Wl,--emit-relocs", "-Wl,--no-relax"]
                    if arch == "aarch64":
                        link.append("-Wl,-init=,-fini=")
                with self.assertRaisesRegex(ValueError, "link options"):
                    sdk.validate_link(link[:-1], arch, phase)
                (root / "link-command").write_text("\n".join(link))
                (root / "args.gn").write_text(gn)
                args = ["clang", "-O2", "--target=" + target, *dtlto.backend_flags(target, phase)]
                stats = dict(restored=2, pending=0, compiled=0, args=args)
                (root / "dtlto.json").write_text(json.dumps(stats))
                if native:
                    log = " out of 2 functions have non-empty execution profile"
                    (root / "cef-bolt.log").write_text("0" + log)
                    with self.assertRaisesRegex(ValueError, "BOLT"):
                        sdk.validate_optimizations(root, arch)
                    (root / "cef-bolt.log").write_text("1" + log)
                sdk.validate_optimizations(root, arch)
                args.pop()
                (root / "dtlto.json").write_text(json.dumps(stats))
                with self.assertRaisesRegex(ValueError, "backend options"):
                    sdk.validate_optimizations(root, arch)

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

    def test_recover_pgo_for_old_link_requires_matching_harness(self):
        gh = pipeline.Artifacts("owner/repo")
        info = {
            "head_branch": "main", "head_sha": "previous", "event": "workflow_dispatch",
            "head_repository": {"full_name": gh.repo}, "path": ".github/workflows/build.yml",
        }
        harness = {"name": "part-aarch64-1-2-0of1", "run": 5, "sha256": "harness"}
        profile = {"name": "part-aarch64-1-3-0of1", "run": 5, "sha256": "profile"}
        state = {
            "arch": "aarch64", "snapshot": {"id": 9}, "next": "cef-sample",
            "layers": {"program": [harness]},
        }
        saved = {
            "arch": "aarch64", "snapshot": {"id": 9}, "commit": "previous",
            "stage": "cef-pgo", "next": "use-shared",
            "layers": {"program": [harness], "cef-pgo": [profile]},
        }
        items = {"state-aarch64-1-3-0of1": 10}
        with tempfile.TemporaryDirectory() as tmp, patch.object(gh, "get", return_value=info), \
             patch.object(gh, "items", return_value=items), patch.object(
                 gh, "download", side_effect=lambda i, m, path: path.write_text(json.dumps(saved))
             ):
            with self.assertRaisesRegex(ValueError, "Untrusted"):
                gh.restore_profile_ref(state, "other-branch", Path(tmp))
            saved["layers"]["program"] = [harness | {"sha256": "different"}]
            with self.assertRaisesRegex(ValueError, "matching"):
                gh.restore_profile_ref(state, "main", Path(tmp))
            saved["layers"]["program"] = [harness]
            gh.restore_profile_ref(state, "main", Path(tmp))
            self.assertEqual(state["layers"]["cef-pgo"], [profile])

    def test_resume_uses_latest_complete_architecture_checkpoint(self):
        gh = pipeline.Artifacts("owner/repo")
        items = {
            "state-x86_64-1-42-0of1": 1,
            "state-x86_64-2-9-0of1": 2,
            "state-x86_64-2-10-0of1": 3,
            "state-x86_64-2-11-0of4": 4,  # incomplete matrix
            "state-aarch64-2-11-0of1": 5,
        }

        def download(artifact, member, path):
            path.write_text(
                json.dumps(
                    {
                        "id": artifact,
                        "worker": 0,
                        "width": 1,
                        "stage": "generate-compile" if artifact in (1, 2) else "rust-harness",
                        "next": "generate-link" if artifact == 2 else "cef-pgo",
                        "key": "k",
                        "arch": "x86_64",
                        "commit": "c",
                        "snapshot": {},
                    }
                )
            )

        with (
            tempfile.TemporaryDirectory() as tmp,
            patch.object(gh, "items", return_value=items),
            patch.object(gh, "download", download),
            contextlib.redirect_stdout(io.StringIO()),
        ):
            self.assertEqual(gh.checkpoint(11, "x86_64", "", Path(tmp))["id"], 3)
            relink = gh.checkpoint(11, "x86_64", "", Path(tmp), training_link=True)
            self.assertEqual(relink["id"], 2)
            del items["state-x86_64-2-9-0of1"]
            with self.assertRaisesRegex(ValueError, "training compile checkpoint"):
                gh.checkpoint(11, "x86_64", "", Path(tmp), training_link=True)
            with self.assertRaises(ValueError):
                gh.checkpoint(11, "ppc64le", "", Path(tmp))

    def test_resume_ids(self):
        self.assertEqual(pipeline.resume_id("123", "x86_64"), 123)
        runs = json.dumps({"aarch64": 456, "riscv64": 123})
        self.assertEqual(pipeline.resume_id(runs, "aarch64"), 456)
        self.assertEqual(pipeline.resume_id(runs, "riscv64"), 123)
        for value in (runs, '{"ppc64le": 1, "wrong": 2}', "true", "-1", "3.5", "null"):
            with self.assertRaises(ValueError):
                pipeline.resume_id(value, "ppc64le")

    def test_resume_update_rejects_changes_to_compile_inputs(self):
        base, head = "a" * 40, "b" * 40
        training = b"ci/cef/pgo-link.sh\0patches/cef-pgo-shutdown.patch\0"
        with patch.object(pipeline.sp, "run") as fetch, patch.object(
            pipeline.sp, "check_output", return_value=training
        ) as diff:
            with self.assertRaisesRegex(ValueError, "revision"):
                pipeline.check_resume_update("main", head, "x86_64")
            fetch.assert_not_called()
            for arch in pipeline.ARCHES:
                self.assertEqual(pipeline.check_resume_update(base, head, arch), arch in pipeline.NATIVE)
            self.assertIn("--no-renames", diff.call_args.args[0])
            diff.return_value = b"ci/cef/dtlto.py\0ci/cef/pipeline.py\0"
            self.assertFalse(pipeline.check_resume_update(base, head, "aarch64"))
            for path in (b"ci/cef/prepare.py", b"ci/cef/engine.sh", b"patches/cef.patch"):
                diff.return_value = training + path + b"\0"
                with self.assertRaisesRegex(ValueError, "inputs changed"):
                    pipeline.check_resume_update(base, head, "riscv64")

    def test_runtime_update_keeps_only_final_sdk_and_tools(self):
        state = dict(stage="rust-train", key="before", layers={
            "sdk": [{}], "tools": [{}], "program": [{}], "rust-bolt": [{}]
        })
        pipeline.restart_rust(state)
        self.assertEqual(state["next"], "rust-generate")
        self.assertEqual(state["layers"], {"sdk": [{"sdk_key": "before"}], "tools": [{}]})
        state.update(stage="rust-use", key="after")
        pipeline.restart_rust(state)
        self.assertEqual(state["layers"]["sdk"][0]["sdk_key"], "before")
        for stage in ("generate-link", "rust-harness", "use-link"):
            state.update(stage=stage)
            with self.assertRaises(ValueError):
                pipeline.restart_rust(state)

    def test_relink_requires_complete_workers_and_matching_phase(self):
        state = {
            "stage": "use-backend", "next": "use-link",
            "layers": {"backend": [{"stage": "use-backend", "worker": i} for i in range(4)]},
        }
        pipeline.check_link_checkpoint(state, "aarch64", False)
        with self.assertRaisesRegex(ValueError, "plain-backend"):
            pipeline.check_link_checkpoint(state, "ppc64le", False)
        state["layers"]["backend"].pop()
        with self.assertRaisesRegex(ValueError, "Missing ThinLTO"):
            pipeline.check_link_checkpoint(state, "aarch64", False)
        with self.assertRaisesRegex(ValueError, "generate-compile"):
            pipeline.check_link_checkpoint(state, "x86_64", True)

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

    def test_power_xnnpack_uses_only_portable_groups(self):
        gn = '} else {\n  xnnpack_deps = []\n}\nif (current_cpu == "riscv64") {\n'
        for name in ("configs_riscv64", "enums_riscv64", "operators_riscv64",
                     "configs_riscv64_standalone", "gemm_arch=rv64gcv-abi=lp64d"):
            gn += (f'    source_set("{name}") {{\n      cflags = []\n'
                   f'      sources = [ "src/src/{name}.c" ]\n    }}\n')
        groups = power_xnnpack.portable_groups(gn)
        self.assertEqual(len(groups), 3)
        patched = power_xnnpack.prepare(gn, groups)
        self.assertIn('":operators_riscv64"', patched)
        self.assertNotIn('":configs_riscv64_standalone"', patched)
        self.assertNotIn('":gemm_arch=', patched)
        with self.assertRaisesRegex(ValueError, "flags"):
            power_xnnpack.portable_groups(gn.replace("cflags = []", 'cflags = ["-march=rv64gc"]'))

    def test_power_vpx_dispatch_requires_a_portable_implementation(self):
        declarations = "void vp9_iht_c(void);\nvoid vp9_iht_vsx(void);\n"
        alias = "#define vp9_iht vp9_iht_vsx\n"
        self.assertEqual(
            power_vpx.dispatch(declarations + alias), declarations + "#define vp9_iht vp9_iht_c\n"
        )
        with self.assertRaisesRegex(ValueError, "No portable"):
            power_vpx.dispatch(alias)
        with self.assertRaisesRegex(ValueError, "dispatch"):
            power_vpx.dispatch(declarations)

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
                output.write_bytes(b"")  # Linked to the cache entry.
                with self.assertRaisesRegex(ValueError, "Unmatched ThinLTO"):
                    run("link")
                self.assertEqual(run("backend")["compiled"], 1)
                dtlto.digest.cache_clear()  # a fresh LLD invocation
                index.write_bytes(b"changed")
                with self.assertRaises(ValueError):
                    run("link")
                self.assertEqual(clang.call_count, 2)
                with self.assertRaisesRegex(RuntimeError, "deadline"):
                    dtlto.link(data, root, "engine", 2, 0)
                result = dtlto.link(data, root, "engine", 2, 10**11)
                self.assertEqual(result["recompiled"], 1)
                self.assertEqual(result["restored"], 1)
                self.assertEqual(clang.call_count, 3)
                self.assertEqual(run("link")["restored"], 1)

    def test_distributor_stops_scheduling_after_compiler_failure(self):
        with tempfile.TemporaryDirectory() as tmp:
            output = str(Path(tmp) / "module.o")
            job = {"args": ["-o", output], "inputs": [], "outputs": [output]}
            data = {"common": {"args": ["clang", "-O2"], "inputs": []}, "jobs": [job] * 10}
            with patch.object(dtlto.subprocess, "run", side_effect=RuntimeError) as clang:
                with self.assertRaises(RuntimeError):
                    dtlto.distribute(data, Path(tmp), "backend", "engine", 1, 10**11)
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

    def test_reuse_sdk_and_tools_for_browser_change(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.simulate(Path(tmp), "aarch64", cached=True, cached_tools=True)

    def test_corrupt_layer_stops_before_build(self):
        with (
            tempfile.TemporaryDirectory() as tmp,
            self.assertRaisesRegex(ValueError, "Invalid digest"),
        ):
            self.simulate(Path(tmp), "x86_64", cached=True, corrupt=True)

    def test_restored_environment_still_requires_matching_inventory(self):
        with (
            tempfile.TemporaryDirectory() as tmp,
            self.assertRaisesRegex(ValueError, "Toolchain changed after restore"),
        ):
            self.simulate(Path(tmp), "ppc64le", drift=True)

    def test_sample_and_resume(self):
        for arch in ("ppc64le", "aarch64"):
            with self.subTest(arch=arch), tempfile.TemporaryDirectory() as tmp:
                self.simulate(Path(tmp), arch, instrument=False, resume=True)

    def test_cached_cross_sdk(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.simulate(Path(tmp), "riscv64", cached=True)

    def test_resume_at_link_across_revisions(self):
        for arch in pipeline.ARCHES:
            with self.subTest(arch=arch), tempfile.TemporaryDirectory() as tmp:
                self.simulate(Path(tmp), arch, relink=True)

    def test_resume_native_package_with_original_sdk(self):
        for instrument in (True, False):
            with tempfile.TemporaryDirectory() as tmp:
                self.simulate(Path(tmp), "aarch64", instrument=instrument, relink=True,
                              after_link=True, package_retry=True)

    def test_resume_after_link_across_revisions(self):
        for arch in ("riscv64", "ppc64le", "aarch64", "x86_64"):
            with self.subTest(arch=arch), tempfile.TemporaryDirectory() as tmp:
                self.simulate(Path(tmp), arch, relink=True, after_link=True)

    def simulate(
        self,
        root,
        arch,
        cached=False,
        cached_tools=False,
        corrupt=False,
        drift=False,
        instrument=True,
        resume=False,
        relink=False,
        after_link=False,
        package_retry=False,
    ):
        control = root / "control"
        (control / "diagnostics").mkdir(parents=True)
        image = b"Alpine with musl-r7"
        snapshot = {"id": "456", "sha256": hashlib.sha256(image).hexdigest()}
        output = root / "output"
        artifacts = {}
        stages = []
        restored = []
        retries = set()
        attempts = {}
        training_updates = []
        cross_steps = []
        training_link = arch == "x86_64" and not after_link
        target = "use-link" if arch in pipeline.NATIVE else "plain-link"
        if training_link:
            target = "generate-link"
        if after_link:
            target = "cef-sample" if arch in pipeline.NATIVE else "rust-plain"
        if package_retry:
            target = "rust-rewrite"
        original_key = pipeline.fingerprint(Path.cwd(), image)

        def docker(cmd, check):
            if cmd[-1] == "ci/cef/start.sh":
                archive = control / "toolchain.tar.zst"
                self.assertEqual(archive.read_bytes(), image)
                inventory = b"updated musl" if drift and stages else image
                (control / "diagnostics/toolchain").write_bytes(inventory)
                archive.unlink()
            elif cmd[-1] == "restore":
                restored.append((control / "layer.tar.zst").read_text())
            elif cmd[-1] == "/repo/ci/cef/pgo-link.sh":
                self.assertIn("generate-compile", restored)
                training_updates.append(len(stages))
            elif cmd[0] == "docker" and Path(cmd[-2]).name in (
                "riscv-cpuinfo.sh", "power_xnnpack.py", "power_vpx.py"
            ):
                cross_steps.append((Path(cmd[-2]).name, cmd[-1]))
                if cmd[-1] == "prepare":
                    self.assertEqual(stages[-1], "prepare")
                else:
                    self.assertIn("plain-compile", restored)
            elif "verify" in cmd and after_link and (arch not in pipeline.NATIVE or package_retry):
                self.assertEqual(cmd[-2], original_key)
            elif "run" in cmd:
                self.assertEqual(cmd[:4], ["docker", "exec", "builder", "env"])
                stage = cmd[-1]
                self.assertEqual("timeout" in cmd, stage.endswith(("-pgo", "-sample", "-train")))
                if relink and stage == target and not training_link and not after_link:
                    self.assertIn(f"ENGINE_KEY={original_key}", cmd)
                elif relink and os.environ["GITHUB_RUN_ID"] == "12":
                    self.assertIn("ENGINE_KEY=updated-key", cmd)
                worker = int(os.environ["SHARD"])
                attempts[stage, worker] = attempts.get((stage, worker), 0) + 1
                parallel = stage.endswith(pipeline.PARALLEL)
                if parallel:
                    attempt = attempts[stage, worker]
                    self.assertEqual(int(os.environ["WIDTH"]), (4, 2, 1)[attempt - 1])
                    if attempt < (1, 2, 3, 1)[worker]:
                        (control / "repeat").touch()
                    # A retry needs only its own previous object files.
                    self.assertTrue(
                        all(
                            not r.startswith(stage + ":") or r == f"{stage}:{worker}"
                            for r in restored
                        )
                    )
                if stage.endswith(("-shared", "-compile")) and stage not in retries:
                    (control / "repeat").touch()
                    retries.add(stage)
                if stage.endswith("-sample") and instrument:
                    (control / "instrument").touch()
                if stage in ("cef-sample", "cef-instrument"):
                    self.assertIn("cef-pgo", restored)
                if stage.endswith("-compile"):
                    shard = stage.replace("-compile", "-shard")
                    self.assertEqual(sum(r.startswith(shard + ":") for r in restored), 7)
                if stage in ("plain-link", "use-link"):
                    self.assertEqual(restored.count(stage.replace("link", "compile")), 2)
                    backend = stage.replace("-link", "-backend")
                    self.assertEqual(sum(r.startswith(backend + ":") for r in restored), 7)
                    self.assertNotIn("generate-compile", restored)
                if stage == "package":
                    if arch in pipeline.NATIVE:
                        self.assertIn("cef-rewrite", restored)
                        self.assertEqual(stages[-1], "rust-rewrite")
                    else:
                        self.assertIn("plain-link", restored)
                        self.assertEqual(stages[-1], "rust-plain")
                stages.append(stage)
            elif "save" in cmd:
                name = stages[-1]
                if name.endswith(pipeline.PARALLEL):
                    name += ":" + os.environ["SHARD"]
                (control / "layer.tar.zst").write_text(name)

        class GitHub(pipeline.Artifacts):
            def get(self, path):
                return {
                    "head_sha": "abcdef",
                    "event": "workflow_dispatch",
                    "head_branch": "main",
                    "head_repository": {"full_name": self.repo},
                    "path": ".github/workflows/build.yml",
                }

            def cached(self, branch, arch, key, required):
                if cached_tools and "tools" in required:
                    artifacts[9, "tools"] = b"tools"
                    return {"tools": [{"run": 9, "name": "tools", "id": "9/tools"}]}
                if not cached or "sdk" not in required:
                    return {}
                artifacts[9, "sdk"] = b"cef-rewrite" if arch in pipeline.NATIVE else b"plain-link"
                return {"sdk": [{"run": 9, "name": "sdk", "id": "9/sdk"}]}

            def items(self, run):
                return {k: f"{r}/{k}" for r, k in artifacts if r == run}

            def download(self, artifact, member, path):
                if member == "toolchain.tar.zst":
                    if artifact != snapshot["id"]:
                        raise ValueError("Wrong toolchain artifact")
                    path.write_bytes(image)
                    return
                run, name = artifact.split("/", 1)
                data = artifacts[int(run), name]
                (control / "sha256").write_text(hashlib.sha256(data).hexdigest())
                path.write_bytes(b"damaged" if corrupt else data)

        env = {
            "ARCH": arch,
            "SNAPSHOT": json.dumps(snapshot),
            "RUNNER_TEMP": str(root),
            "GITHUB_RUN_ID": "11",
            "GITHUB_RUN_ATTEMPT": "1",
            "GITHUB_REPOSITORY": "test/repo",
            "GITHUB_SHA": "abcdef",
            "GITHUB_REF_NAME": "main",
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
            patch.object(pipeline, "check_resume_update", return_value=training_link),
            patch.object(pipeline.sp, "check_output", return_value=b""),
            patch.object(pipeline, "original_fingerprint", return_value=original_key),
            patch.object(pipeline, "fingerprint", wraps=pipeline.fingerprint) as fingerprint,
            contextlib.redirect_stdout(io.StringIO()),
        ):
            workers = [0, 1] if arch in pipeline.NATIVE else [0]
            slot = 0
            rounds = 32 if arch in pipeline.NATIVE else 18
            for _ in range(rounds):
                slot += 1
                combined = {}
                for worker in reversed(workers):
                    os.environ.update(
                        SLOT=str(slot),
                        INDEX=str(workers.index(worker)),
                        WIDTH=str(len(workers)),
                        SHARD=str(worker),
                    )
                    restored.clear()
                    for path in control.glob("*"):
                        if path.is_file():
                            path.unlink()
                    output.write_text("")
                    pipeline.main()
                    result = dict(line.split("=", 1) for line in output.read_text().splitlines())
                    if "layer" in result:
                        data = (control / "layer.tar.zst").read_bytes()
                        self.assertEqual(
                            hashlib.sha256(data).hexdigest(), (control / "sha256").read_text()
                        )
                        artifacts[int(os.environ["GITHUB_RUN_ID"]), result["layer"]] = data
                    if "checkpoint" in result:
                        artifacts[int(os.environ["GITHUB_RUN_ID"]), result["checkpoint"]] = (
                            control / "state.json"
                        ).read_bytes()
                    for k, v in result.items():
                        if k.startswith(("state", "work")) or k in (
                            "next",
                            "width",
                            "parallel_stage",
                        ):
                            self.assertEqual(combined.setdefault(k, v), v)
                # Later rounds and manual resumes get only the checkpoint.
                os.environ.pop("SNAPSHOT", None)
                if combined["next"] == "done":
                    break
                # Mirror the workflow's matrix and its exclusion of empty positions.
                workers = [0]
                if "parallel_stage" in combined:
                    workers = [int(combined.get(f"work{i}", -1)) for i in range(4)]
                    workers = [i for i in workers if i != -1]
                os.environ["PREVIOUS"] = json.dumps(combined)
                if relink and combined["next"] == target and "parallel_stage" not in combined:
                    slot = 0
                    fingerprint.return_value = "updated-key"
                    os.environ.update(
                        PREVIOUS="", RESUME_RUN=json.dumps({arch: 11}),
                        GITHUB_RUN_ID="12", GITHUB_SHA="new",
                    )
                if resume and workers == [2] and any(s.endswith("-shard") for s in stages):
                    resume = False
                    slot = 0
                    workers = [0]
                    os.environ.update(PREVIOUS="", RESUME_RUN="11", GITHUB_RUN_ID="12")
            self.assertEqual(stages[-1], "package")
            fixes = {"ppc64le": ["power_xnnpack.py", "power_vpx.py"], "riscv64": ["riscv-cpuinfo.sh"]}
            self.assertEqual(cross_steps, [] if cached else [
                (name, action) for action in ("prepare", "link") for name in fixes.get(arch, [])
            ])
            self.assertEqual(training_updates, [i for i, s in enumerate(stages) if s == "generate-link"])
            expected = list(pipeline.stages(arch, cached=cached))
            if not instrument:
                expected = [s for s in expected if not s.endswith(("-instrument", "-train"))]
            self.assertEqual(list(dict.fromkeys(s for s in stages if s != "tools")), expected)
            self.assertEqual(
                stages.count("tools"), int(arch in pipeline.NATIVE and not cached_tools)
            )
            for stage in expected:
                if stage.endswith(pipeline.PARALLEL):
                    self.assertEqual([attempts[stage, i] for i in range(4)], [1, 2, 3, 1])


class Sharding(unittest.TestCase):
    def test_graph_keeps_prerequisites_shared(self):
        graph = [
            '"0" [label="gen.h"]',
            '"1" [label="input.cc"]',
            '"2" [label="generator.o"]',
            '"3" [label="cxx", shape=ellipse]',
            '"1" -> "3"',
            '"3" -> "2"',
            '"2" -> "0" [label="run"]',
        ]
        for i in range(8):
            graph.extend(
                [
                    f'"o{i}" [label="obj/{i}.o"]',
                    f'"c{i}" [label="cc", shape=ellipse]',
                    f'"1" -> "c{i}"',
                    f'"0" -> "c{i}" [arrowhead=none style=dotted]',
                    f'"c{i}" -> "o{i}"',
                ]
            )
        shared, groups = shards.partition(graph, 4)
        self.assertEqual(shared, ["gen.h"])
        self.assertEqual(groups, [[f"obj/{i}.o", f"obj/{i + 4}.o"] for i in range(4)])

    def test_merge_rejects_mixed_revisions_or_missing_worker(self):
        group = [
            {
                "worker": i,
                "width": 4,
                "active": [0, 1, 2, 3],
                "stage": "plain-shard",
                "next": "plain-compile",
                "key": "key",
                "arch": "ppc64le",
                "commit": "main",
                "snapshot": {},
                "layers": {},
            }
            for i in range(4)
        ]
        with self.assertRaises(ValueError):
            pipeline.merge(group[:-1])
        group[-1]["snapshot"] = {"id": "other"}
        with self.assertRaisesRegex(ValueError, "Mismatched build workers"):
            pipeline.merge(group)
        group[-1]["snapshot"] = {}
        group[-1]["key"] = "stale"
        with self.assertRaises(ValueError):
            pipeline.merge(group)

    def test_collect_omits_interrupted_and_unowned_objects(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp)
            (out / "uf-0.json").write_text('["ok.o","partial.o"]')
            (out / "ok.o").write_bytes(b"complete")
            (out / "partial.o").write_bytes(b"incomplete")
            (out / ".ninja_log").write_text(
                "# ninja log v5\n0\t0\t1\tok.o\t1\n0\t0\t1\tother.o\t2\n"
            )
            args = out, 0, 0, out / "fragment", out / "listing"
            with self.assertRaises(FileNotFoundError):
                shards.collect(*args)
            (out / "ok.o.d").write_text("ok.o: ok.cc")
            shards.collect(*args)
            self.assertNotIn("other", (out / "fragment").read_text())
            self.assertNotIn("partial", (out / "listing").read_text())
