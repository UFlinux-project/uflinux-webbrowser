#!/usr/bin/env python3
"""Resolve build targets and publication policy for GitHub Actions."""
import argparse
import json
from pathlib import Path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=["check", "list", "matrix"])
    parser.add_argument("arches", nargs="*")
    parser.add_argument("--public", action="store_true")
    parser.add_argument("--optimize", action="store_true")
    args = parser.parse_args()
    path = Path(__file__).resolve().parents[1] / "config" / "arches.json"
    arches = json.loads(path.read_text())["arches"]
    selected = args.arches or list(arches)
    if len(set(selected)) != len(selected) or set(selected) - arches.keys():
        parser.error("architectures must be unique and listed in config/arches.json")
    if args.public and set(selected) != set(arches):
        parser.error("public releases require every configured architecture")
    for arch, configured in arches.items():
        if configured.get("bolt") and not configured["optimize"]:
            parser.error(f"{arch}: BOLT rewrites the optimized tree, so it needs optimize")
    # BOLT is a step after the profile-guided compile rather than another kind of
    # build, and the two are configured separately because what they cost differs:
    # BOLT wants a toolchain built from source for the architecture and a training
    # run of the finished binary. A tree that is packaged straight out of the
    # optimized compiler is an ordinary package, only less tuned, so either one can
    # be off while the other is on - and a configuration that asks for BOLT without
    # PGO asks for the rewrite of a tree that would not exist.
    rows = []
    for arch in selected:
        optimize = arches[arch]["optimize"] and (args.public or args.optimize)
        rows.append({"arch": arch, "runner": arches[arch]["runner"],
                     "optimize": optimize,
                     "bolt": arches[arch].get("bolt", False) and optimize})
    if args.command == "matrix":
        print(json.dumps({"include": rows}, separators=(",", ":")))
    else:
        print("\n".join(selected))


if __name__ == "__main__":
    main()
