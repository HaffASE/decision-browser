"""Offline orchestration defects; these synthetic cases are not native acceptance."""
from contextlib import redirect_stdout
import hashlib
import io
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import seal_evidence
import shared_runner
import validate_limits as validate

HERE = Path(__file__).resolve().parent
CASE_NAMES = [engine + '-' + case for case in ('wall75', 'attempts', 'bytes')
              for engine in ('decision-browser', 'jev-ra')]
HELPER_PINS = {
    'deadline_case.py': '3651acc0d6fa06244dfb399d33dde540cb71c95974072e87b788257d7853291a',
    'supervisor.py': '83a4c55a1ea426df1c2b8d3ac88e85beb6f9cfd6f702f9c2acc225b8db7488ae',
    'wire_cap_case.py': '0de63d04825ea9879e88ef22abac5a2696e03c11570d65aa7cbb79b83b58be54',
    'wire_limiter.py': '3b98cae960cb0647602ef23625eeae114662278cc688c87f995487352215c8e4',
    'prepare_chrome.py': 'fed2e5dc68e378efb518d18c38e1fe41af6fa05f1bca1a57df40c54bd282c115',
}


class RunnerTests(unittest.TestCase):
    def exercise(self, failures=(), raise_at=()):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name).resolve()
        evidence, runtime = root / 'evidence', root / 'runtime'
        evidence.mkdir()
        runtime.mkdir()
        chrome = runtime / 'chrome'
        chrome.write_bytes(b'owned mocked Chrome, never executed')
        calls = []

        def invoke(stage, command, output, environment, workspace, timeout):
            calls.append({'stage': stage, 'command': [str(item) for item in command],
                          'environment': dict(environment), 'timeout': timeout})
            if stage == 'chrome' and stage not in failures:
                (output / 'chrome/chrome-input.json').write_text(json.dumps({'extracted': {'binary': str(chrome)}}))
            if stage in raise_at:
                raise OSError('original injected stage error')
            return {'stage': stage, 'state': 'completed', 'attempts': 1,
                    'exit_code': 1 if stage in failures else 0, 'pid': len(calls) + 100}

        with patch.object(shared_runner, 'sha', return_value=validate.CHROME_BINARY_SHA):
            records = shared_runner.stages(HERE, evidence, root, runtime,
                {'PATH': '/usr/bin', 'LANG': 'en_US.UTF-8', 'IGNORED_AMBIENT': 'omitted'}, invoke=invoke)
        return root, evidence, runtime, records, calls

    def test_all_six_once_and_distinct_new_evidence(self):
        _, evidence, _, records, calls = self.exercise()
        self.assertEqual([row['stage'] for row in records],
                         ['build', 'chrome', 'db-observer-venv', 'db-observer-install'] + CASE_NAMES)
        self.assertTrue(all(row['attempts'] == 1 and row['exit_code'] == 0 for row in records))
        rows = json.loads((evidence / 'case-runs.json').read_bytes())
        self.assertEqual([row['name'] for row in rows], CASE_NAMES)
        self.assertEqual(len({row['evidence_directory'] for row in rows}), 6)
        for row in rows:
            self.assertEqual(Path(row['evidence_directory']), evidence / 'cases' / row['name'])
            self.assertFalse(Path(row['evidence_directory']).exists())
        for call in calls[4:]:
            self.assertEqual(call['command'].count('--case'), 1)
            self.assertNotIn('--fixture', call['command'])
            self.assertIn(call['command'][call['command'].index('--case') + 1], ('wall75', 'attempts', 'bytes'))
            self.assertLessEqual(call['timeout'], 360)

    def test_each_failed_case_preserves_original_and_later_siblings(self):
        for failing in CASE_NAMES:
            with self.subTest(stage=failing):
                _, evidence, _, records, _ = self.exercise(failures=(failing,))
                self.assertEqual([row['stage'] for row in records[4:]], CASE_NAMES)
                self.assertEqual([row['stage'] for row in records if row['exit_code'] != 0], [failing])
                self.assertTrue(all(row['attempts'] == 1 for row in records[4:]))
                retained = json.loads((evidence / 'case-runs.json').read_bytes())
                self.assertEqual(next(row for row in retained if row['name'] == failing)['exit_code'], 1)

    def test_stage_exception_retains_original_and_independent_cases(self):
        _, _, _, records, _ = self.exercise(raise_at=('decision-browser-wall75',))
        failed = next(row for row in records if row['stage'] == 'decision-browser-wall75')
        self.assertEqual((failed['state'], failed['error_class']), ('failed', 'OSError'))
        self.assertEqual(records[-1]['stage'], 'jev-ra-bytes')
        self.assertEqual(records[-1]['exit_code'], 0)

    def test_build_or_observer_failure_only_skips_db_cases(self):
        for failing in ('build', 'db-observer-venv', 'db-observer-install'):
            with self.subTest(stage=failing):
                _, evidence, _, records, _ = self.exercise(failures=(failing,))
                rows = json.loads((evidence / 'case-runs.json').read_bytes())
                for row in rows:
                    db = row['engine'] == 'decision-browser'
                    self.assertEqual(row['state'], 'skipped' if db else 'completed')
                    self.assertEqual(row['native_attempts'], 0 if db else 1)
                self.assertEqual([row['stage'] for row in records[4:]], CASE_NAMES)

    def test_chrome_failure_skips_all_six_without_native_attempts(self):
        _, evidence, _, records, _ = self.exercise(failures=('chrome',))
        self.assertTrue(all(row['state'] == 'skipped' and row['attempts'] == 0 for row in records[4:]))
        self.assertEqual(len(json.loads((evidence / 'case-runs.json').read_bytes())), 6)

    def test_observer_install_is_hash_pinned_and_clean(self):
        _, _, _, _, calls = self.exercise()
        call = next(row for row in calls if row['stage'] == 'db-observer-install')
        for flag in ('--isolated', '--require-hashes', '--only-binary=:all:', '--no-deps', '--no-cache-dir'):
            self.assertIn(flag, call['command'])
        self.assertNotIn('IGNORED_AMBIENT', call['environment'])
        self.assertEqual(call['environment']['PIP_CONFIG_FILE'], '/dev/null')
        self.assertNotIn('GITHUB_TOKEN', call['environment'])

    def test_failed_process_logs_keep_original_and_scrubbed_digests(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            raw = b'/Users/private-person/owned/original failure\n'

            def popen(command, **kwargs):
                kwargs['stdout'].write(raw)
                kwargs['stderr'].write(b'original stderr\n')
                class Process:
                    pid = 321
                    def wait(self, timeout):
                        return 9
                return Process()

            with patch.object(shared_runner.subprocess, 'Popen', side_effect=popen):
                result = shared_runner.run_stage('owned-failure', ['never-executed'], root, {}, root, 180)
            retained = (root / 'owned-failure.stdout').read_bytes()
            self.assertEqual(result['exit_code'], 9)
            self.assertEqual(result['stdout']['original_sha256'], hashlib.sha256(raw).hexdigest())
            self.assertEqual(result['stdout']['retained_sha256'], hashlib.sha256(retained).hexdigest())
            self.assertTrue(result['stdout']['sanitized'])
            self.assertNotIn(b'/Users/private-person', retained)

    def test_helpers_keep_accepted_original_bytes(self):
        for name, expected in HELPER_PINS.items():
            self.assertEqual(hashlib.sha256((HERE / name).read_bytes()).hexdigest(), expected, name)

    def test_shell_and_namespace(self):
        self.assertEqual(subprocess.run(['bash', '-n', str(HERE / 'run.sh')], capture_output=True).returncode, 0)
        shell = (HERE / 'run.sh').read_text()
        self.assertIn('t19-macos-limits-evidence', shell)
        self.assertIn('validate_limits.py', shell)
        self.assertIn('trap finish EXIT', shell)
        self.assertNotIn('validate_shared', shell)

    def test_sanitizer_excludes_binary_and_symlinks_and_binds_redaction(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            original = b'/Users/private-person/owned/error\n'
            (root / 'original.log').write_bytes(original)
            (root / 'archive.zip').write_bytes(b'PK\x03\x04mock archive')
            (root / 'external-link').symlink_to('/dev/null')
            result = seal_evidence.sanitize(root)
            self.assertEqual(len(result['excluded_generated_files']), 2)
            self.assertEqual(result['private_path_redactions'][0]['original_sha256'], hashlib.sha256(original).hexdigest())
            self.assertNotIn(b'/Users/private-person', (root / 'original.log').read_bytes())
            self.assertFalse((root / 'archive.zip').exists())
            self.assertFalse((root / 'external-link').is_symlink())

    def test_original_failure_cannot_be_promoted_by_successful_replay(self):
        with tempfile.TemporaryDirectory() as temporary:
            workspace = Path(temporary)
            root = workspace / validate.EVIDENCE_NAME
            root.mkdir()
            (root / 'original.log').write_text('original failure retained\n')
            with redirect_stdout(io.StringIO()) as output, patch.object(seal_evidence, 'handoff'), patch.object(seal_evidence, 'assess') as replay:
                result = seal_evidence.seal(workspace, HERE, 7)
            self.assertEqual(result, 1)
            replay.assert_not_called()
            status = json.loads((root / 'evidence-status.json').read_bytes())
            self.assertEqual(status['original_step_exit_code'], 7)
            self.assertEqual(status['status'], 'INCOMPLETE_NATIVE_MACOS_LIMITS')
            self.assertIn('T19_MACOS_LIMITS_EVIDENCE_FINAL ', output.getvalue())
            for line in (root / 'SHA256SUMS').read_text().splitlines():
                digest, name = line.split('  ', 1)
                self.assertEqual(hashlib.sha256((root / name).read_bytes()).hexdigest(), digest)

    def test_seal_requires_exact_replay_even_after_zero_exit(self):
        for published_matches in (True, False):
            with self.subTest(published_matches=published_matches), tempfile.TemporaryDirectory() as temporary:
                workspace = Path(temporary)
                root = workspace / validate.EVIDENCE_NAME
                root.mkdir()
                actual = {'status': 'PASS_SIX_NATIVE_MACOS_HARD_LIMIT_OBSERVATIONS', 'complete': True}
                published = actual if published_matches else dict(actual, complete=False)
                (root / 'verification.json').write_text(json.dumps(published) + '\n')
                with redirect_stdout(io.StringIO()), patch.object(seal_evidence, 'handoff') as pins, patch.object(seal_evidence, 'assess', return_value=actual):
                    result = seal_evidence.seal(workspace, HERE, 0)
                self.assertEqual(result, 0 if published_matches else 1)
                pins.assert_called_once_with(HERE)

    def test_cleanup_rejects_changed_owner_without_deletion(self):
        with tempfile.TemporaryDirectory(prefix='jm.', dir='/tmp') as temporary:
            root = Path(temporary).resolve()
            (root / 'owner.json').write_text('{}')
            current = root.stat()
            owner = {'uid': current.st_uid, 'device': current.st_dev, 'inode': current.st_ino + 1,
                     'marker_sha256': validate.sha(root / 'owner.json')}
            with self.assertRaisesRegex(AssertionError, 'owner_changed'):
                shared_runner.cleanup(root, owner)
            self.assertTrue(root.exists())


if __name__ == '__main__':
    unittest.main()
