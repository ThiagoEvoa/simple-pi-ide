#!/usr/bin/env python3
"""Public CLI regression checks for the release evidence runner (no GUI needed)."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

RUNNER = Path(__file__).with_name('native_release_spi051.py')


class ReleaseEvidenceCLI(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix='spi051-runner-test.')
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        (self.root / 'tests').mkdir()
        shutil.copy(RUNNER, self.root / 'tests' / RUNNER.name)
        (self.root / 'src').mkdir()
        (self.root / 'src/main.rs').write_text('fn main() {}\n')
        self.git('init', '-q')
        self.git('add', '.')
        self.git('-c', 'user.name=SPI051 fixture', '-c', 'user.email=fixture@example.invalid',
                 '-c', 'commit.gpgsign=false', 'commit', '-qm', 'Fixture')
        self.revision = self.git('rev-parse', 'HEAD').strip()
        self.pi = self.root / 'pi'
        self.pi.write_text('#!/bin/sh\necho 1.10.0\n')
        self.pi.chmod(0o755)
        self.output = self.root / 'evidence'

    def git(self, *args):
        return subprocess.check_output(['git', '-C', str(self.root), *args], text=True, stderr=subprocess.STDOUT)

    def run_cli(self, *extra, env=None):
        return subprocess.run([sys.executable, '-B', str(self.root / 'tests' / RUNNER.name),
                               '--actual-pi', str(self.pi), '--revision', self.revision,
                               '--evidence-dir', str(self.output), *extra],
                              capture_output=True, text=True, env=env, timeout=30)

    def test_wrong_pi_version_never_runs_checks_or_reports_pass(self):
        result = self.run_cli()
        self.assertEqual(result.returncode, 1, result.stderr)
        evidence = json.loads((self.output / 'results.json').read_text())
        self.assertEqual(evidence['release_status'], 'BLOCKED')
        self.assertEqual(evidence['environment']['pi_version'], '1.10.0')
        self.assertEqual(evidence['checks'], [])
        self.assertTrue(any('exact Pi 1.9.0' in item for item in evidence['blockers']))

    def test_evidence_is_never_overwritten(self):
        self.output.mkdir()
        marker = self.output / 'results.json'
        marker.write_text('prior evidence')
        result = self.run_cli()
        self.assertEqual(result.returncode, 2)
        self.assertEqual(marker.read_text(), 'prior evidence')

    def test_source_drift_refuses_pinned_app_claim(self):
        (self.root / 'src/main.rs').write_text('fn main() { panic!() }\n')
        result = self.run_cli()
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse((self.output / 'results.json').exists())
        self.assertIn('panic!', (self.output / 'pin.log').read_text())

    @unittest.skipUnless(sys.platform == 'darwin', 'runner requires actual macOS')
    def test_failed_check_is_persisted_and_partial_run_stays_blocked(self):
        self.pi.write_text('#!/bin/sh\necho 1.9.0\n')
        tools = self.root / 'bin'
        tools.mkdir()
        cargo = tools / 'cargo'
        cargo.write_text('#!/bin/sh\necho deliberate-check-failure\nexit 7\n')
        cargo.chmod(0o755)
        result = self.run_cli('--only', 'format', env=dict(os.environ, PATH=str(tools) + os.pathsep + os.environ['PATH']))
        self.assertEqual(result.returncode, 1, result.stderr)
        evidence = json.loads((self.output / 'results.json').read_text())
        self.assertEqual(evidence['release_status'], 'BLOCKED')
        self.assertEqual(evidence['checks'][0]['exit_code'], 7)
        self.assertEqual(evidence['checks'][0]['status'], 'FAIL')
        self.assertIn('deliberate-check-failure', evidence['checks'][0]['tail'])
        self.assertTrue(any('Partial run' in item for item in evidence['blockers']))

    @unittest.skipUnless(sys.platform == 'darwin', 'runner requires actual macOS')
    def test_timeout_is_recorded_as_failure_not_success(self):
        self.pi.write_text('#!/bin/sh\necho 1.9.0\n')
        tools = self.root / 'bin'
        tools.mkdir()
        cargo = tools / 'cargo'
        cargo.write_text('#!/bin/sh\nif [ "$1" = "-V" ]; then echo fixture; exit 0; fi\nexec /bin/sleep 30\n')
        cargo.chmod(0o755)
        result = self.run_cli('--only', 'format', '--timeout', '1',
                              env=dict(os.environ, PATH=str(tools) + os.pathsep + os.environ['PATH']))
        self.assertEqual(result.returncode, 1, result.stderr)
        evidence = json.loads((self.output / 'results.json').read_text())
        self.assertEqual(evidence['checks'][0]['exit_code'], 124)
        self.assertTrue(evidence['checks'][0]['timed_out'])
        self.assertEqual(evidence['checks'][0]['status'], 'FAIL')
        self.assertEqual(evidence['release_status'], 'BLOCKED')


if __name__ == '__main__':
    unittest.main()
