"""Protect the target and version boundaries between preview and full releases."""

import contextlib
import importlib.util
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from scripts import apk3

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location("release", ROOT / "scripts/check-release.py")
release = importlib.util.module_from_spec(spec)
with patch.dict(sys.modules, apk3=apk3):
    spec.loader.exec_module(release)


class Candidates(unittest.TestCase):
    def setUp(self):
        stack = contextlib.ExitStack()
        self.addCleanup(stack.close)
        directory = stack.enter_context(tempfile.TemporaryDirectory())
        stack.enter_context(contextlib.chdir(directory))
        recipe = Path("aports/uflinux-webbrowser/APKBUILD")
        recipe.parent.mkdir(parents=True)
        recipe.write_text("pkgname=uflinux-webbrowser\npkgver=160\npkgrel=0\n")
        Path("assets").mkdir()
        self.metadata = {}
        stack.enter_context(patch.object(apk3, "metadata", side_effect=self.metadata.__getitem__))

    def candidates(self, targets, version="160_pre1-r0"):
        for arch in targets:
            path = Path("candidate") / arch / f"uflinux-webbrowser-{version}.{arch}.apk"
            path.parent.mkdir(parents=True)
            path.touch()
            self.metadata[path] = {
                "pkgname": "uflinux-webbrowser",
                "origin": "uflinux-webbrowser",
                "pkgver": version,
                "arch": arch,
            }

    def test_signed_pair(self):
        self.candidates(release.NATIVE)
        release.stage("preview")
        self.assertEqual(len(list(Path("assets").glob("*.apk"))), 2)

    def test_missing_arm64(self):
        self.candidates(["x86_64"])
        with self.assertRaises(ValueError):
            release.stage("preview")

    def test_wrong_version_and_architecture(self):
        self.candidates(release.NATIVE)
        with self.assertRaises(ValueError):
            release.stage("native")
        next(iter(self.metadata.values()))["arch"] = "ppc64le"
        with self.assertRaises(ValueError):
            release.stage("preview")

    def test_full_build(self):
        self.candidates(release.ALL, "160-r0")
        with self.assertRaises(ValueError):
            release.stage("preview")
        release.stage("all")
        self.assertEqual(len(list(Path("assets").glob("*.apk"))), 4)
