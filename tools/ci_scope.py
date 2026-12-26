#!/usr/bin/env python3
"""Decide which CI checks a commit can affect.

Compare a PR merge or dispatched squash with its first parent. A push
can contain several commits, so compare with the pre-push tree. Missing
history selects every group.
"""
from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys

CHECKS = ("host", "boot")

# Paths whose change can alter what the QEMU boot tests observe.
BOOT_PREFIXES = ("kernel/", "boot/", "drivers/", "installer/", "desktop/", "system/", ".github/workflows/")
BOOT_FILES = {
    "build.sh", "Makefile", "tools/elf_images.py",
    "tools/fixtures/fault_probe.rs", "tools/fixtures/sound_probe.rs", "tools/fixtures/thread_probe.rs", "tools/fixtures/narrow_program.rs",
    "tools/fixtures/direct3d_probe.rs", "tools/make_windows_probe.sh", "tools/fixtures/init_probe.rs", "tools/fixtures/power_probe.rs", "tools/fixtures/disk_probe.rs", "tools/fixtures/save_probe.rs", "tools/fixtures/interpreter_probe.rs", "tools/fixtures/interpreter_probe.ld",
}
BOOT_TOOL_PREFIXES = ("tools/qemu_", "tools/run_qemu", "tools/ovmf_", "tools/make_", "tools/debian_system", "tools/build_busybox", "tools/build_nvidia", "tools/build_desktop",
                      "tools/bootstrap_toolchain", "tools/ci_scope")


def _documentation(path: str) -> bool:
    return path.startswith("docs/") or path.endswith(".md")


def classify(paths: list[str]) -> dict[str, bool]:
    """Return which checks the changed paths can affect."""
    host = any(not _documentation(p) for p in paths)
    boot = any(p.startswith(BOOT_PREFIXES) or p in BOOT_FILES or p.startswith(BOOT_TOOL_PREFIXES)
               for p in paths)
    return {"host": host, "boot": boot}


def changed_paths() -> list[str] | None:
    base = "HEAD^1"
    if os.getenv("GITHUB_EVENT_NAME") == "push":
        base = os.getenv("PUSH_BEFORE", "")
        if not re.fullmatch("[0-9a-f]{40}", base):
            return None
    try:
        out = subprocess.run(["git", "diff", "--no-renames", "--name-only", "-z", base, "HEAD", "--"],
                             capture_output=True, check=True).stdout
    except (OSError, subprocess.CalledProcessError):
        return None
    return [os.fsdecode(path) for path in out.split(b"\0") if path]


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--github-output", help="append name=true/false lines to this file")
    args = parser.parse_args(argv)
    paths = changed_paths()
    scope = {name: True for name in CHECKS} if paths is None else classify(paths)
    print("changed paths:" if paths is not None else "changed paths unavailable; running every check")
    for path in paths or []:
        print(f"  {path!r}")
    lines = [f"{name}={'true' if scope[name] else 'false'}" for name in CHECKS]
    print("\n".join(lines))
    if args.github_output:
        with open(args.github_output, "a", encoding="utf-8") as handle:
            handle.write("\n".join(lines) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
