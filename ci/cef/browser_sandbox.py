"""Prepare the Docker seccomp profile for native Chromium workloads on the host."""

import argparse
import hashlib
import json
import os
import signal
import subprocess as sp
import sys
from pathlib import Path

from pipeline import NATIVE

REVISION = "8c7b0d245fcc96dcb12ded02e1c2a976933cda90"
DEFAULT = f"https://raw.githubusercontent.com/moby/profiles/{REVISION}/seccomp/default.json"
SHA256 = "3320527d4568265ac97a077609b1bfd4cfd0d789eeb9239b7e094b1526675406"

# Linux UAPI flags. Both native runners pass clone flags in argument zero.
CLONE_NEWUSER = 0x10000000
CLONE_NEWPID = 0x20000000
CLONE_NEWNET = 0x40000000


def browser_profile(raw):
    if hashlib.sha256(raw).hexdigest() != SHA256:
        raise ValueError("Unexpected Moby seccomp profile")
    profile = json.loads(raw)
    # Chromium 160's Credentials probes and enters a user namespace.
    # NamespaceSandbox creates the zygote and forks isolated children.
    for syscall, flags in (
        ("clone", CLONE_NEWUSER | signal.SIGCHLD),
        ("unshare", CLONE_NEWUSER),
        ("clone", CLONE_NEWUSER | CLONE_NEWPID | CLONE_NEWNET | signal.SIGCHLD),
        ("clone", CLONE_NEWPID | signal.SIGCHLD),
    ):
        profile["syscalls"].append(
            {
                "names": [syscall],
                "action": "SCMP_ACT_ALLOW",
                "args": [{"index": 0, "op": "SCMP_CMP_EQ", "value": flags}],
            }
        )
    return profile


def runs_browser(env):
    if env["ARCH"] not in NATIVE:
        return False
    previous = json.loads(env.get("PREVIOUS") or "{}")
    if not previous:
        # A manual resume discovers its stage after starting the container.
        return bool(env.get("RESUME_RUN"))
    stage = previous["next"]
    # The last Rust rewrite also installs and tests the finished package.
    return stage.endswith(("-pgo", "-sample", "-train")) or stage in ("rust-rewrite", "package")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("preview", "source"))
    args = parser.parse_args()
    active = args.mode == "preview" or runs_browser(os.environ)
    # Probe once before the expensive native source build as well.
    if not active and not (
        os.environ["ARCH"] in NATIVE and os.environ["SLOT"] == "1" and os.environ["SHARD"] == "0"
    ):
        return
    raw = sp.check_output(["curl", "-fsSL", "--retry", "4", "--retry-all-errors", DEFAULT])
    path = Path(os.environ["RUNNER_TEMP"]) / "cef-seccomp.json"
    path.write_text(json.dumps(browser_profile(raw)))
    option = f"--security-opt=seccomp={path}"
    # Ensure an unprivileged browser can create nested user namespaces on this runner.
    probe = [
        "docker",
        "run",
        "--rm",
        "--network=none",
        "--user=1000:1000",
        option,
        "alpine:3.25.0",
        "unshare",
        "-Ur",
        "unshare",
        "-Ur",
        "true",
    ]
    # The runners use stdout as a single Docker option.
    if sp.run(probe, check=False, stdout=sys.stderr).returncode:
        raise SystemExit("Chromium sandbox preflight failed: cannot create nested user namespaces")
    if active:
        print(option)


if __name__ == "__main__":
    main()
