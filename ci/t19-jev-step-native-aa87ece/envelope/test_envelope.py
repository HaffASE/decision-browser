"""Synthetic CI integrity/failure controls; no browser, package or provider runs."""
from contextlib import redirect_stdout
import io
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import zipfile

import ci_contract as c
import run_cases
import verify_source
import verify_upload


class EnvelopeTests(unittest.TestCase):
    def metadata(self, selected='linux', digest='b' * 64, size=1, conclusion='success'):
        return {'run': {'id': 1, 'head_sha': 'a' * 40, 'head_branch': c.BRANCH,
                    'repository': {'full_name': c.REPOSITORY}, 'event': 'push', 'run_attempt': 1,
                    'status': 'completed', 'conclusion': conclusion},
                'jobs': {'jobs': [{'id': 2, 'run_id': 1, 'name': c.PINS[selected]['job'],
                                  'status': 'completed', 'conclusion': conclusion}]},
                'artifacts': {'artifacts': [{'id': 3, 'name': c.artifact_name(selected, 1), 'expired': False,
                    'workflow_run': {'id': 1, 'head_sha': 'a' * 40}, 'digest': 'sha256:' + digest, 'size_in_bytes': size}]}}

    def check_metadata(self, rows, selected='linux'):
        return verify_upload.metadata(**rows, selected=selected, run_id=1, job_id=2, artifact_id=3,
                                      commit='a' * 40, zip_sha256='b' * 64)

    def test_both_official_platform_receipts_and_failed_job_are_retained(self):
        for selected in c.PINS:
            self.check_metadata(self.metadata(selected), selected)
            job, _ = self.check_metadata(self.metadata(selected, conclusion='failure'), selected)
            self.assertEqual(job['conclusion'], 'failure')

    def test_changed_official_identity_attempt_digest_or_expiry_is_rejected(self):
        mutations = [('run', 'head_sha', 'c' * 40), ('run', 'run_attempt', 2), ('run', 'event', 'workflow_dispatch'),
                     ('run', 'head_branch', 'main'), ('job', 'name', 'wrong'), ('job', 'run_id', 9),
                     ('artifact', 'expired', True), ('artifact', 'digest', 'sha256:' + 'd' * 64),
                     ('artifact', 'name', 'unrelated-artifact')]
        for kind, key, value in mutations:
            with self.subTest(kind=kind, key=key):
                rows = self.metadata()
                target = rows['run'] if kind == 'run' else rows['jobs']['jobs'][0] if kind == 'job' else rows['artifacts']['artifacts'][0]
                target[key] = value
                with self.assertRaises(AssertionError):
                    self.check_metadata(rows)

    def test_archive_rejects_traversal_symlink_and_duplicate(self):
        for kind in ('traversal', 'symlink', 'duplicate'):
            with self.subTest(kind=kind), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                archive = root / 'input.zip'
                with zipfile.ZipFile(archive, 'w') as zipped:
                    if kind == 'traversal':
                        zipped.writestr('../escape', 'original')
                    elif kind == 'symlink':
                        entry = zipfile.ZipInfo('link')
                        entry.external_attr = 0o120777 << 16
                        zipped.writestr(entry, '../escape')
                    else:
                        zipped.writestr('row', 'first')
                        with self.assertWarns(UserWarning):
                            zipped.writestr('row', 'second')
                output = root / 'output'
                output.mkdir()
                with self.assertRaises(AssertionError):
                    verify_upload.unpack(archive, output)
                self.assertFalse((root / 'escape').exists())

    def test_inventory_requires_every_retained_byte_and_no_extra_files(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / 'proof.json').write_text('{}\n')
            (root / 'SHA256SUMS').write_text(c.sha(root / 'proof.json') + '  proof.json\n')
            self.assertEqual(len(c.inventory(root)), 1)
            (root / 'extra').write_text('unsealed')
            with self.assertRaises(AssertionError):
                c.inventory(root)
            (root / 'extra').unlink()
            (root / 'proof.json').write_text('{"changed":true}\n')
            with self.assertRaises(AssertionError):
                c.inventory(root)

    def suite(self, failures=(), allowed=True):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name)
        (root / 'cases').mkdir()
        invocations = []
        def invoke(name, args, evidence, workspace, env, timeout):
            invocations.append(name)
            if name in c.CASES:
                case = root / 'cases' / name
                case.mkdir()
                c.save(case / 'verification.json', {'status': 'PASS_NATIVE_JEV_STEP_CASE'})
            return {'name': name, 'state': 'completed', 'exit_code': 1 if name in failures else 0,
                    'attempts': 1, 'timeout_seconds': timeout}
        rows = run_cases.run_suite('linux', root, root, Path('/tmp/owned-CfT'), {},
                                  invoke=invoke, safe=lambda: allowed)
        return root, rows, invocations

    def test_original_case_failure_keeps_later_independent_cases_and_first_exit(self):
        root, rows, calls = self.suite(failures=('stock_below',))
        self.assertEqual([row['case'] for row in rows], list(c.CASES))
        self.assertEqual(rows[0]['exit_code'], 1)
        self.assertFalse(rows[0]['verified'])
        self.assertTrue(all(row['verified'] for row in rows[1:]))
        self.assertEqual(len(calls), 6)
        self.assertEqual(json.loads((root / 'case-runs.json').read_bytes()), rows)

    def test_replay_failure_is_preserved_and_does_not_retry_native_case(self):
        _, rows, calls = self.suite(failures=('metered_below-replay',))
        self.assertFalse(rows[1]['verified'])
        self.assertEqual(rows[1]['replay_exit_code'], 1)
        self.assertEqual(calls.count('metered_below'), 1)
        self.assertTrue(rows[2]['verified'])

    def test_unsafe_owned_chrome_prerequisite_skips_without_native_attempt(self):
        _, rows, calls = self.suite(allowed=False)
        self.assertEqual(calls, [])
        self.assertTrue(all(row['state'] == 'skipped' and row['native_attempts'] == 0 for row in rows))

    def test_suite_failure_preserves_original_replay_exit(self):
        root, _, _ = self.suite()
        def invoke(name, args, evidence, workspace, env, timeout):
            c.save(root / 'cases/suite-verification.json', {'status': 'PASS_NATIVE_JEV_STEP_SUITE'})
            return {'name': name, 'state': 'completed', 'exit_code': 7, 'attempts': 1}
        result = run_cases.replay_suite('linux', root, root, {}, invoke=invoke)
        self.assertFalse(result['verified'])
        self.assertEqual(result['exit_code'], 7)
        self.assertEqual(c.read(root / 'commands.json')[-1]['name'], 'suite-replay')

    def evidence(self, root, selected='linux', failed=False):
        host = {'source_commit': c.SOURCE, 'source_tree': c.TREE, 'github_run_id': 1, 'github_sha': 'a' * 40,
                'platform': selected, 'job': c.PINS[selected]['job'], 'run_attempt': 1}
        c.save(root / 'run-started.json', host)
        c.save(root / 'source-guard.json', {'status': 'PASS_EXACT_TEXT_OVERLAY', 'transport_commit': 'a' * 40,
             'source_commit': c.SOURCE, 'source_tree': c.TREE, 'platform': selected})
        rows = []
        for name in c.CASES:
            path = root / 'cases' / name
            path.mkdir(parents=True)
            c.save(path / 'verification.json', {'status': 'PASS_NATIVE_JEV_STEP_CASE'})
            rows.append({'case': name, 'native_attempts': 1, 'state': 'completed', 'exit_code': 1 if failed and name == c.CASES[0] else 0,
                'replay_exit_code': 0, 'verified': not (failed and name == c.CASES[0]),
                'reported_native_status': 'PASS_NATIVE_JEV_STEP_CASE', 'verification_sha256': c.sha(path / 'verification.json')})
        c.save(root / 'shared-cleanup.json', {'owner_identity_verified': True, 'runtime_removed': True,
                                            'remaining_owned_processes': [], 'archives_uploaded': False})
        c.save(root / 'cases/suite-verification.json', {'status': 'PASS_NATIVE_JEV_STEP_SUITE'})
        suite = {'exit_code': 0, 'state': 'completed', 'verified': True, 'reported_status': 'PASS_NATIVE_JEV_STEP_SUITE',
                 'verification_sha256': c.sha(root / 'cases/suite-verification.json')}
        status = dict(host, suite_replay=suite, status='INCOMPLETE_HOSTED_JEV_STEP_CONTROLS' if failed else 'PASS_HOSTED_JEV_STEP_CONTROLS',
                      native_case_attempts=3, case_statuses=rows)
        with redirect_stdout(io.StringIO()) as out:
            self.assertEqual(run_cases.seal(root, status), 1 if failed else 0)
        return out.getvalue()

    def test_official_upload_end_to_end_preserves_success_or_original_failure(self):
        for failed in (False, True):
            with self.subTest(failed=failed), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                evidence = root / 'evidence'
                evidence.mkdir()
                log = root / 'official.log'
                log.write_text(self.evidence(evidence, failed=failed))
                archive = root / 'official.zip'
                with zipfile.ZipFile(archive, 'w') as zipped:
                    for path in evidence.rglob('*'):
                        if path.is_file():
                            zipped.write(path, str(path.relative_to(evidence)))
                digest = c.sha(archive)
                rows = self.metadata(digest=digest, size=archive.stat().st_size, conclusion='failure' if failed else 'success')
                proof = verify_upload.verify(archive, log, selected='linux', **rows,
                    run_id=1, job_id=2, artifact_id=3, commit='a' * 40, zip_sha256=digest)
                self.assertEqual(proof['reported_native_complete'], not failed)
                self.assertFalse(proof['native_semantic_replay_performed_by_this_verifier'])
                self.assertEqual(proof['original_envelope']['case_statuses'][0]['exit_code'], 1 if failed else 0)

    def test_marker_must_be_unique(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / 'official.log'
            path.write_text(run_cases.MARKER + ' {}\n' + run_cases.MARKER + ' {}\n')
            with self.assertRaises(AssertionError):
                verify_upload.marker(path)

    def test_archive_exclusion_prevents_successful_seal(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / 'binary.zip').write_bytes(b'PK\x03\x04private binary')
            with redirect_stdout(io.StringIO()):
                self.assertEqual(run_cases.seal(root, {'status': 'PASS_HOSTED_JEV_STEP_CONTROLS', 'platform': 'linux'}), 1)
            self.assertFalse((root / 'binary.zip').exists())
            self.assertEqual(c.read(root / 'evidence-status.json')['hygiene']['excluded'][0]['path'], 'binary.zip')

    def test_source_guard_rejects_extra_additions_and_changed_base(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            names = [c.WORKFLOW, c.NAMESPACE + '/envelope/verify_source.py']
            for name in names:
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text('frozen text\n')
            pins = root / c.NAMESPACE / 'envelope-pins.json'
            c.save(pins, {'source_commit': c.SOURCE, 'source_tree': c.TREE, 'ref': c.REF,
                          'files': {name: c.sha(root / name) for name in names}})
            event = root / 'event.json'
            c.save(event, {'before': '0' * 40, 'after': 'a' * 40, 'ref': c.REF, 'forced': False})
            env = {'GITHUB_EVENT_PATH': str(event), 'GITHUB_REPOSITORY': c.REPOSITORY, 'GITHUB_EVENT_NAME': 'push',
                   'GITHUB_REF': c.REF, 'GITHUB_SHA': 'a' * 40, 'GITHUB_RUN_ATTEMPT': '1',
                   'GITHUB_JOB': c.PINS['macos']['job'], 'RUNNER_ENVIRONMENT': 'github-hosted',
                   'RUNNER_OS': 'macOS', 'RUNNER_ARCH': 'ARM64'}
            expected = names + [c.NAMESPACE + '/envelope-pins.json']
            def git(command, **kwargs):
                args = command[1:]
                if args == ['rev-parse', 'HEAD']:return 'a' * 40 + '\n'
                if args[0] == 'rev-list':return 'a' * 40 + ' ' + c.SOURCE + '\n'
                if args[0] == 'rev-parse':return c.TREE + '\n'
                if args[0] == 'diff':return ''.join('A\0' + name + '\0' for name in expected)
                if args[0] == 'status':return ''
                raise AssertionError(args)
            with patch.dict(os.environ, env, clear=True), patch.object(verify_source.platform, 'system', return_value='Darwin'), patch.object(verify_source.platform, 'machine', return_value='arm64'), patch.object(verify_source.platform, 'mac_ver', return_value=('15.0', (), '')), patch.object(verify_source.subprocess, 'check_output', side_effect=git), patch.object(verify_source.os, 'getuid', return_value=501):
                self.assertEqual(verify_source.verify(root, 'macos')['status'], 'PASS_EXACT_TEXT_OVERLAY')
                expected.append('src/unpermitted.rs')
                with self.assertRaises(AssertionError):
                    verify_source.verify(root, 'macos')


if __name__ == '__main__':
    unittest.main()
