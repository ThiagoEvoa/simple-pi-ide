#!/usr/bin/env python3
"""SPI-052 regression checks for the fast-verification release gate.

These prove the dependency between validation and publication WITHOUT
publishing anything:

  1. ``scripts/fast-checks.sh`` exits non-zero when any constituent check
     fails, and aggregates every failure (it is not stop-at-first).
  2. The release workflow's ``release`` job structurally ``needs`` the
     ``validate`` job, so a failed gate makes publication ineligible; a
     build-only success cannot bypass the tests.
  3. The PR/main validation workflow runs with least privilege
     (``contents: read``) and never obtains release write access.

Hosted GitHub execution is NOT proven here: these are local static and
fixture checks. A hosted pass still requires the real workflow run.
"""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "fast-checks.sh"
RELEASE_YML = ROOT / ".github" / "workflows" / "macos-release.yml"
FAST_YML = ROOT / ".github" / "workflows" / "fast-checks.yml"

CHECK_NAMES = [
    "library tests",
    "behavior suite",
    "dev-probes tests",
    "packaging tests",
    "release-runner tests",
    "clippy",
    "clippy (dev-probes)",
]


def _job_block(text, job):
    """Return the raw lines of a top-level job under ``jobs:`` (indent 2)."""
    lines = text.splitlines()
    header = f"  {job}:"
    if header not in lines:
        raise AssertionError(f"job {job!r} not found")
    start = lines.index(header)
    block = []
    for line in lines[start + 1:]:
        if line.strip() and not line.startswith("    "):
            break
        block.append(line)
    return "\n".join(block)


def _run_script_with_stubs(exit_code):
    """Run the real gate with disposable cargo/python3 stubs.

    The stubs replace the real checks so the test never builds or runs the
    suite; only the gate's aggregation/exit behavior is exercised.
    """
    with tempfile.TemporaryDirectory(prefix="spi052-gate.") as tmp:
        stub_bin = Path(tmp) / "bin"
        stub_bin.mkdir()
        for name in ("cargo", "python3"):
            stub = stub_bin / name
            stub.write_text(f"#!/bin/sh\nexit {exit_code}\n")
            stub.chmod(0o755)
        env = dict(os.environ, PATH=f"{stub_bin}{os.pathsep}{os.environ['PATH']}")
        return subprocess.run(
            ["bash", str(SCRIPT)], env=env, text=True, capture_output=True, timeout=120
        )


class GateFailurePropagation(unittest.TestCase):
    def test_failing_check_makes_gate_exit_nonzero_and_report_every_failure(self):
        result = _run_script_with_stubs(3)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        for name in CHECK_NAMES:
            self.assertIn(f"-- FAIL: {name}", result.stdout)
        self.assertIn("FAST CHECKS FAILED", result.stdout)

    def test_all_passing_checks_make_gate_exit_zero(self):
        result = _run_script_with_stubs(0)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("FAST CHECKS PASSED", result.stdout)
        for name in CHECK_NAMES:
            self.assertIn(f"-- PASS: {name}", result.stdout)

    def test_gate_script_never_contains_publication_commands(self):
        text = SCRIPT.read_text()
        self.assertNotIn("gh release", text)
        self.assertNotIn("release create", text)

class ReleaseWorkflowGateDependency(unittest.TestCase):
    def test_release_job_requires_successful_validation(self):
        text = RELEASE_YML.read_text()
        release = _job_block(text, "release")
        validate = _job_block(text, "validate")
        # Publication is ineligible unless the same SHA passed validation.
        self.assertIn("needs: validate", release)
        self.assertIn("scripts/fast-checks.sh", validate)
        # Validation runs with least privilege and no release write access.
        self.assertIn("contents: read", validate)
        self.assertNotIn("contents: write", validate)

    def test_release_job_keeps_its_write_permission(self):
        release = _job_block(RELEASE_YML.read_text(), "release")
        self.assertIn("contents: write", release)


class PrWorkflowLeastPrivilege(unittest.TestCase):
    def test_fast_checks_workflow_runs_on_pr_and_main_with_read_only(self):
        text = FAST_YML.read_text()
        self.assertIn("pull_request:", text)
        self.assertIn("branches: [main]", text)
        self.assertIn("contents: read", text)
        # PR validation must never obtain release write access.
        self.assertNotIn("contents: write", text)
        self.assertIn("scripts/fast-checks.sh", text)

    def test_fast_checks_concurrency_is_grouped_per_pr(self):
        text = FAST_YML.read_text()
        # Per-PR grouping keeps one PR's checks from cancelling unrelated PRs.
        self.assertIn("github.event.pull_request.number || github.ref", text)
        self.assertIn("cancel-in-progress: true", text)


if __name__ == "__main__":
    unittest.main()
