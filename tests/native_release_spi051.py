#!/usr/bin/env python3
"""Pinned SPI-051 release evidence. macOS GUI/Accessibility required; no installs.

python3 -B tests/native_release_spi051.py --actual-pi /path/to/cli.js \
    --revision <full-app-SHA> --evidence-dir /tmp/spi051-release

Runs native UI fixtures sequentially (do not use the mouse/keyboard). Pi is real;
model endpoints are disposable loopback fixtures, not remote authentication.
Exit 0 = all executed checks passed AND no release gaps; exit 1 = blocked/failed.
Evidence is saved after every check. Never interpret a fixture exit as full release
approval. The suite deliberately keeps failed checks and SPI-050 accessibility gaps
visible. No VoiceOver/global-settings manipulation.
"""
import argparse
import datetime
import hashlib
import json
import os
from pathlib import Path
import platform
import signal
import subprocess
import sys
import tempfile
import time

PINNED_PI = '1.9.0'


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def plan(repo, pi, output):
    # SPI-064: the probe binaries and the probe-dependent actual-Pi behavior
    # tests compile only with the explicit dev-probes feature. The runner
    # requests that feature deliberately so it keeps building every retained
    # tool and running the gated spi01* checks instead of silently skipping
    # them (a default-feature run would match zero spi01* tests).
    checks = [('build', ['cargo', 'build', '--locked', '--bins', '--features', 'dev-probes'], 'build; dev-probes keeps the gated probe binaries in the compile check'),
              ('runner-regressions', [sys.executable, '-B', str(repo / 'tests/test_release_spi051.py')], 'public runner CLI, disposable Git fixtures'),
              ('behavior', ['cargo', 'test', '--locked', '--test', 'behavior', '--', '--test-threads=1'], 'scripted GPUI user actions'),
              ('real-pi-behavior', ['cargo', 'test', '--locked', '--features', 'dev-probes', '--test', 'behavior', 'spi01', '--', '--ignored', '--nocapture', '--test-threads=1'], 'real Pi + loopback, GPUI user actions; dev-probes required for the gated spi01* checks'),
              ('unit-and-doc', ['cargo', 'test', '--locked', '--features', 'dev-probes', '--lib', '--bins'], 'automated; dev-probes keeps the probe unit tests in the run'),
              ('doctests', ['cargo', 'test', '--locked', '--doc'], 'automated'),
              ('format', ['cargo', 'fmt', '--all', '--', '--check'], 'static'),
              ('clippy', ['cargo', 'clippy', '--locked', '--all-targets'], 'static; warnings are not errors')]
    native = [
        ('016', [], True), ('019', [], True), ('021', [], True),
        ('022', [], True), ('023', [], False),
        ('024', [], False), ('024', ['--scenario', 'rejected'], False),
        ('025', ['--entry', 'terminate'], False),
        ('026', [], True), ('027', [], True), ('028', [], True),
        ('030', [], True), ('031', [], True), ('031', ['--shared'], True),
        ('033', [], True), ('034', [], True), ('035', [], True), ('036', [], True),
        ('037', [], True), ('038', ['--case', 'git'], True),
        ('038', ['--case', 'non-git'], True), ('038', ['--case', 'no-git'], True),
        ('038', ['--case', 'unborn'], True), ('039', [], True),
        ('039', ['--case', 'non-git'], True), ('040', [], True),
        ('041', [], True), ('045', [], True), ('046', [], True),
        ('047', [], True), ('048', [], True), ('049', [], False)]
    # Older fixtures have no evidence-dir flag; their stdout remains evidence.
    no_evidence_flag = {'016', '019'}
    for number, extra, actual in native:
        name = 'native-' + number + ('-' + '-'.join(x.lstrip('-') for x in extra) if extra else '')
        command = [sys.executable, '-B', str(repo / 'tests' / f'native_spi{number}.py')]
        if actual:
            command += ['--actual-pi', str(pi)]
        if number not in no_evidence_flag:
            command += ['--evidence-dir', str(output / name)]
        checks.append((name, command + extra, 'native macOS UI, real Pi + loopback' if actual else 'native macOS UI, scripted Pi'))
    checks.append(('native-commands', [sys.executable, '-B', str(repo / 'tests/native_release_spi051_commands.py'),
                                       '--actual-pi', str(pi), '--evidence-dir', str(output / 'native-commands')],
                   'native macOS UI, real Pi + loopback; /new /resume /session /tree'))
    return checks


def execute(command, cwd, env, log, timeout):
    with log.open('wb') as stream:
        try:
            process = subprocess.Popen(command, cwd=cwd, env=env, stdout=stream, stderr=subprocess.STDOUT,
                                       start_new_session=True)
        except OSError as error:
            stream.write((str(error) + '\n').encode())
            return 127, False

        def terminate_owned_group():
            try:
                os.killpg(process.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                pass
            # Descendants may outlive their parent; terminate the whole owned group.
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            process.wait()

        try:
            code = process.wait(timeout=timeout)
            if code:
                terminate_owned_group()
            return code, False
        except subprocess.TimeoutExpired:
            terminate_owned_group()
            return 124, True
        except BaseException:
            terminate_owned_group()
            raise


def main():
    # Cancellation must reach the owned fixture group, not orphan its UI/Pi.
    def interrupted(_signum, _frame):
        raise KeyboardInterrupt
    signal.signal(signal.SIGTERM, interrupted)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--actual-pi', type=Path, required=True)
    parser.add_argument('--revision', required=True)
    parser.add_argument('--evidence-dir', type=Path, required=True)
    parser.add_argument('--only', nargs='+', help='Exact check names; partial runs remain blocked')
    parser.add_argument('--timeout', type=int, default=300)
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    output = args.evidence_dir.resolve()
    output.mkdir(parents=True, exist_ok=True)
    if list(output.iterdir()):
        parser.error('evidence directory must be empty (do not overwrite previous runs)')
    pi = args.actual_pi.resolve(strict=True)
    revision = subprocess.check_output(['git', 'rev-parse', args.revision + '^{commit}'], cwd=repo, text=True).strip()
    # Check every shipped input and preexisting fixture against the pinned tree.
    # A new evidence runner/report does not alter the app being verified.
    paths = ['src', 'extensions', 'Cargo.toml', 'Cargo.lock', 'tests/behavior.rs', 'tests/behavior', 'tests/support']
    pinned_tests = subprocess.check_output(['git', 'ls-tree', '-r', '--name-only', revision, '--', 'tests'], cwd=repo, text=True)
    paths += [path for path in pinned_tests.splitlines() if path.startswith('tests/native_spi') and path.endswith('.py')]
    with (output / 'pin.log').open('wb') as stream:
        subprocess.run(['git', 'diff', '--exit-code', revision, '--', *paths], cwd=repo,
                       stdout=stream, stderr=subprocess.STDOUT, check=True)
    checks = plan(repo, pi, output)
    if args.only:
        unknown = set(args.only) - {name for name, _, _ in checks}
        if unknown:
            parser.error('unknown checks: ' + ', '.join(sorted(unknown)))
        checks = [check for check in checks if check[0] in args.only]
    evidence = {'schema': 1, 'app_revision': revision, 'started_utc': datetime.datetime.now(datetime.timezone.utc).isoformat(),
                'environment': {'platform': platform.platform(), 'machine': platform.machine(),
                                'python': sys.version.split()[0], 'pi_path': str(pi), 'pi_sha256': digest(pi),
                                'runner_sha256': digest(Path(__file__)),
                                'command_fixture_sha256': digest(repo / 'tests/native_release_spi051_commands.py')
                                if (repo / 'tests/native_release_spi051_commands.py').exists() else None},
                'selected_checks': [name for name, _, _ in checks],
                'checks': [], 'release_status': 'BLOCKED',
                'blockers': [
                    'SPI050 known accessibility failures remain unresolved; see tests/native_spi050.md. Not rerun or waived here.'
                ],
                'limits': ['Local configured loopback providers only: no personal credentials, remote-provider/model-quality or network-auth claim.',
                           'CLI handoff is close-one-before-opening, never concurrent external writers.',
                           'Scripted Pi cancellation failures are labeled separately from real Pi cancellation.',
                           'Native fixtures operate the production app with physical clicks/keys and observe AX/files/CLI results.']}
    if args.only:
        evidence['blockers'].append('Partial run selected; omitted checks are unverified.')

    def save():
        target = output / 'results.json'
        temporary = target.with_suffix('.tmp')
        temporary.write_text(json.dumps(evidence, indent=2) + '\n')
        temporary.replace(target)

    save()
    # Version check and tool versions are checks too, not unrecorded preconditions.
    version_log = output / 'pi-version.log'
    code, _ = execute([str(pi), '--version'], repo, os.environ.copy(), version_log, 30)
    version = version_log.read_text(errors='replace').strip()
    evidence['environment']['pi_version'] = version
    if code or version != PINNED_PI or sys.platform != 'darwin':
        evidence['blockers'].append(f'Requires macOS and exact Pi {PINNED_PI}; observed {sys.platform}, {version!r}, exit {code}.')
        save()
        return 1
    for name, command in [('macos', ['sw_vers']), ('rust', ['rustc', '-Vv']), ('cargo', ['cargo', '-V']), ('node', ['node', '-v'])]:
        log = output / (name + '.log')
        code, _ = execute(command, repo, os.environ.copy(), log, 30)
        evidence['environment'][name] = {'exit_code': code, 'output': log.read_text(errors='replace').strip()}
    with tempfile.TemporaryDirectory(prefix='spi051-path.') as temporary:
        Path(temporary, 'pi').symlink_to(pi)
        env = dict(os.environ, PATH=temporary + os.pathsep + os.environ.get('PATH', ''), PYTHONDONTWRITEBYTECODE='1')
        for name, command, boundary in checks:
            record = {'id': name, 'command': command, 'boundary': boundary, 'status': 'RUNNING'}
            evidence['checks'].append(record)
            save()
            log = output / (name + '.log')
            started = time.monotonic()
            code, timed_out = execute(command, repo, env, log, args.timeout)
            lines = log.read_text(errors='replace').splitlines()
            record.update(exit_code=code, timed_out=timed_out, elapsed_seconds=round(time.monotonic() - started, 2),
                          status='PASS' if code == 0 else 'FAIL', log=log.name, log_sha256=digest(log), tail=lines[-3:])
            if name in ('behavior', 'real-pi-behavior', 'unit-and-doc'):
                record['test_results'] = [line for line in lines if line.startswith(('test ', 'test result:'))]
            observations = output / name / 'observations.json'
            if observations.exists():
                values = json.loads(observations.read_text())
                record['observed_stages'] = [value.get('stage') for value in values if isinstance(value, dict)]
            binary = repo / 'target/debug/simple-pi-ide'
            if name == 'build' and code == 0:
                evidence['environment']['app_sha256'] = digest(binary)
            save()
            print(f'{name}: exit={code}', flush=True)
            for line in lines[-3:]:
                print(line, flush=True)
            # Never run UI checks with an old or failed build.
            if name == 'build' and code:
                evidence['blockers'].append('Build failed; downstream checks were not run.')
                break
    evidence['finished_utc'] = datetime.datetime.now(datetime.timezone.utc).isoformat()
    if any(check.get('exit_code') != 0 for check in evidence['checks']):
        evidence['blockers'].append('One or more checks failed; inspect each check and its retained log.')
    # Revalidate shipped inputs after the run; no source mutation is allowed.
    log = output / 'pin-after.log'
    code, _ = execute(['git', 'diff', '--exit-code', revision, '--', *paths], repo, os.environ.copy(), log, 30)
    if code:
        evidence['blockers'].append('Pinned shipped inputs changed during the run; results are stale.')
    binary = repo / 'target/debug/simple-pi-ide'
    if binary.exists() and digest(binary) != evidence['environment'].get('app_sha256'):
        evidence['blockers'].append('App binary changed during the run or build was omitted; runtime provenance unverified.')
    evidence['release_status'] = 'BLOCKED' if evidence['blockers'] else 'PASS'
    save()
    return 1 if evidence['blockers'] else 0


if __name__ == '__main__':
    sys.exit(main())
