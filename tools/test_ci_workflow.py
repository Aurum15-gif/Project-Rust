#!/usr/bin/env python3
"""Check what GitHub itself does not: that no job of the workflow can fail unnoticed."""
from __future__ import annotations

import os
import shlex
import subprocess
import unittest
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[1]
WORKFLOWS = ROOT / ".github" / "workflows"
# `main` requires a job with this name.
GATE = "Assemble, link, and boot with OVMF"


class WorkflowTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.jobs = yaml.safe_load((WORKFLOWS / "native-validation.yml").read_text(encoding="utf-8"))["jobs"]
        cls.gate_name, cls.gate = next(item for item in cls.jobs.items() if item[1]["name"] == GATE)

    def test_the_required_job_always_runs_and_waits_for_all_others(self) -> None:
        self.assertEqual(self.gate["if"], "always()")
        self.assertEqual(set(self.gate["needs"]), set(self.jobs) - {self.gate_name})
        given = " ".join(self.gate["steps"][-1]["env"].values())
        for job in self.gate["needs"]:
            self.assertIn(f"needs.{job}.result", given)

    def test_the_required_job_passes_only_if_every_selected_job_did(self) -> None:
        def passes(source: str, emulator: str, boot: str) -> bool:
            return subprocess.run(["bash", "-e", "-c", self.gate["steps"][-1]["run"]], capture_output=True,
                                  env={**os.environ, "SOURCE": source, "EMULATOR": emulator, "BOOT": boot},
                                  ).returncode == 0
        good, tests, none = " ".join(["success"] * 3), " ".join(["success"] * 4), " ".join(["skipped"] * 4)
        self.assertTrue(passes(good, tests, "true"))
        self.assertTrue(passes(good, none, "false"))
        for outcome in ("failure", "cancelled", "skipped"):
            for place in range(4):
                emulator = tests.split()
                emulator[place] = outcome
                self.assertFalse(passes(good, " ".join(emulator), "true"))
                self.assertFalse(passes(good, " ".join(emulator), "false"))
            for source in (f"{outcome} success success", f"success {outcome} success", f"success success {outcome}"):
                self.assertFalse(passes(source, tests, "true"))
                self.assertFalse(passes(source, none, "false"))
        # A build that failed early does not know what to select.
        self.assertFalse(passes("failure success success", none, ""))
        self.assertFalse(passes(good, none, ""))

    def test_only_caches_may_fail_unnoticed(self) -> None:
        for name, job in self.jobs.items():
            self.assertNotIn("continue-on-error", job)
            for step in job["steps"]:
                if step.get("continue-on-error"):
                    with self.subTest(job=name, step=step["name"]):
                        self.assertEqual(step["uses"], "actions/cache@v4")

    def test_workflows_reference_existing_scripts(self) -> None:
        for path in WORKFLOWS.iterdir():
            workflow = yaml.safe_load(path.read_text(encoding="utf-8"))
            for job in workflow["jobs"].values():
                for step in job.get("steps", []):
                    for word in shlex.split(step.get("run", ""), comments=True):
                        script = Path(word)
                        if script.suffix in (".py", ".sh") and script.parts[0] in ("tools", ".github"):
                            with self.subTest(workflow=path.name, script=word):
                                self.assertTrue((ROOT / script).is_file(), f"Missing script: {word}")


if __name__ == "__main__":
    unittest.main(verbosity=2)
