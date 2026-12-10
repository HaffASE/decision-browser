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
                c.save(case / 'verification.json', {'status': 'PASS_NATIVE_INSTALLED_DB_STEP_CASE'})
            return {'name': name, 'state': 'completed', 'exit_code': 1 if name in failures else 0,
                    'attempts': 1, 'timeout_seconds': timeout}
        rows = run_cases.run_suite('linux', root, root, Path('/tmp/owned-CfT'), {},
                                  archive=Path('/tmp/mock-archive'), package_proof=Path('/tmp/mock-build.json'),
                                  probe_python=Path('/tmp/mock-python'), invoke=invoke, safe=lambda: allowed)
        return root, rows, invocations

    def test_original_case_failure_keeps_later_independent_cases_and_first_exit(self):
        root, rows, calls = self.suite(failures=('ordinary_below',))
        self.assertEqual([row['case'] for row in rows], list(c.CASES))
        self.assertEqual(rows[0]['exit_code'], 1)
        self.assertFalse(rows[0]['verified'])
        self.assertTrue(all(row['verified'] for row in rows[1:]))
        self.assertEqual(len(calls), 4)
        self.assertEqual(json.loads((root / 'case-runs.json').read_bytes()), rows)

    def test_replay_failure_is_preserved_and_does_not_retry_native_case(self):
        _, rows, calls = self.suite(failures=('diagnostic_boundary-replay',))
        self.assertFalse(rows[1]['verified'])
        self.assertEqual(rows[1]['replay_exit_code'], 1)
        self.assertEqual(calls.count('diagnostic_boundary'), 1)
        self.assertTrue(rows[0]['verified'])

    def test_unsafe_owned_chrome_prerequisite_skips_without_native_attempt(self):
        _, rows, calls = self.suite(allowed=False)
        self.assertEqual(calls, [])
        self.assertTrue(all(row['state'] == 'skipped' and row['native_attempts'] == 0 for row in rows))

    def test_suite_failure_preserves_original_replay_exit(self):
        root, _, _ = self.suite()
        def invoke(name, args, evidence, workspace, env, timeout):
            c.save(root / 'cases/suite-verification.json', {'status': 'PASS_NATIVE_INSTALLED_DB_STEP_SUITE'})
            return {'name': name, 'state': 'completed', 'exit_code': 7, 'attempts': 1}
        result = run_cases.replay_suite('linux', root, root, {}, invoke=invoke)
        self.assertFalse(result['verified'])
        self.assertEqual(result['exit_code'], 7)
        self.assertEqual(c.read(root / 'commands.json')[-1]['name'], 'suite-replay')

    def build(self, failing=None):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name).resolve()
        evidence, runtime = root / 'evidence', root / 'runtime'
        evidence.mkdir()
        runtime.mkdir()
        calls = []
        def invoke(name, args, output, workspace, env, timeout):
            calls.append({'name': name, 'args': list(map(str, args)), 'env': dict(env), 'timeout': timeout})
            if name == 'source-archive':
                (runtime / 'source.tar').write_bytes(b'synthetic source archive, never extracted')
            if name == 'prepare-source':
                (runtime / 'preload-source').mkdir()
                c.save(evidence / 'build/preload-source-proof.json', {'patch_sha256': 'c' * 64})
            if name == 'build-candidate' and failing != name:
                candidate = runtime / 'candidate'
                archive = candidate / 'candidate/decision-browser-0.4.0-x86_64-unknown-linux-gnu.tar.gz'
                archive.parent.mkdir(parents=True)
                archive.write_bytes(b'synthetic native archive, never installed')
                c.save(candidate / 'build.json', {'status': 'PASS', 'source_commit': c.SOURCE, 'source_tree': c.TREE,
                    'archive_filename': archive.name, 'archive_sha256': c.sha(archive), 'smoke_pass': True,
                    'benchmark_feature': {'name': c.FEATURE, 'enabled': True, 'default': False, 'patch_sha256': 'c' * 64}})
                (candidate / 'cargo-release.stderr').write_text(str(runtime) + '/source: original diagnostic\n')
            return {'name': name, 'state': 'completed', 'attempts': 1, 'exit_code': 1 if name == failing else 0}
        result = run_cases.build_candidate(evidence, root, runtime, {'PATH': '/usr/bin'}, invoke=invoke)
        return evidence, runtime, result, calls

    def test_exact_build_bootstrap_uses_owned_cache_tmp_and_omits_archive_upload(self):
        root, runtime, (archive, proof), calls = self.build()
        self.assertTrue(archive.is_relative_to(runtime))
        self.assertEqual(proof, root / 'build/build.json')
        self.assertEqual([row['name'] for row in calls], ['source-archive', 'prepare-source', 'cargo-fetch', 'build-candidate'])
        fetch = next(row for row in calls if row['name'] == 'cargo-fetch')
        self.assertIn('--locked', fetch['args'])
        self.assertEqual(fetch['env']['CARGO_HOME'], str(runtime / 'cargo'))
        self.assertEqual(fetch['env']['TMPDIR'], str(runtime / 'build-tmp'))
        self.assertTrue(Path(fetch['env']['TMPDIR']).is_dir())
        self.assertEqual(fetch['env']['RUSTUP_TOOLCHAIN'], '1.100.0')
        self.assertNotIn('GITHUB_TOKEN', fetch['env'])
        build = next(row for row in calls if row['name'] == 'build-candidate')
        self.assertEqual(build['args'][build['args'].index('--expected-rustc-version') + 1], '1.100.0')
        self.assertFalse(any(root.rglob('*.tar.gz')))
        self.assertNotIn(str(runtime), (root / 'build/cargo-release.stderr').read_text())
        omitted = c.read(root / 'build/runtime-only-files.json')
        self.assertEqual(omitted[0]['sha256'], c.sha(archive))
        retained = c.read(root / 'build/text-retention.json')
        self.assertTrue(any(row['sanitized'] for row in retained))

    def test_native_cases_keep_original_build_command_records(self):
        root, _, (archive, proof), _ = self.build()
        (root / 'cases').mkdir()
        original = c.read(root / 'commands.json')
        def invoke(name, args, output, workspace, env, timeout):
            if name in c.CASES:
                case = root / 'cases' / name
                case.mkdir()
                c.save(case / 'verification.json', {'status': 'PASS_NATIVE_INSTALLED_DB_STEP_CASE'})
            return {'name': name, 'state': 'completed', 'attempts': 1, 'exit_code': 0}
        run_cases.run_suite('linux', root, root, Path('/tmp/mock-CfT'), {}, archive=archive,
            package_proof=proof, probe_python=Path('/tmp/mock-python'), invoke=invoke)
        retained = c.read(root / 'commands.json')
        self.assertEqual(retained[:4], original)
        self.assertEqual(len(retained), 8)

    def test_original_fetch_failure_skips_build_without_hidden_retry(self):
        root, _, result, calls = self.build(failing='cargo-fetch')
        self.assertEqual(result, (None, None))
        self.assertEqual([row['name'] for row in calls], ['source-archive', 'prepare-source', 'cargo-fetch'])
        rows = c.read(root / 'commands.json')
        self.assertEqual(rows[2]['exit_code'], 1)
        self.assertEqual(rows[3]['state'], 'skipped')
        self.assertEqual(rows[3]['attempts'], 0)

    def test_observer_setup_is_private_and_hash_locked(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            evidence, runtime = root / 'evidence', root / 'runtime'
            evidence.mkdir()
            runtime.mkdir()
            c.save(evidence / 'commands.json', [])
            calls = []
            def invoke(name, args, output, workspace, env, timeout):
                calls.append((name, list(map(str, args)), dict(env)))
                return {'name': name, 'state': 'completed', 'attempts': 1, 'exit_code': 0}
            python = run_cases.observer(evidence, root, runtime, {'PATH': '/usr/bin', 'UNRELATED': 'omitted'}, invoke=invoke)
            self.assertEqual(python, runtime / 'observer/bin/python')
            _, args, env = calls[1]
            for flag in ('--isolated', '--require-hashes', '--only-binary=:all:', '--no-deps'):
                self.assertIn(flag, args)
            self.assertEqual(env['PIP_CONFIG_FILE'], '/dev/null')
            self.assertNotIn('UNRELATED', env)

    def build_proof_fixture(self, root):
        root.mkdir()
        patch = b'synthetic exact patch for integrity tests only\n'
        for name in ('source-proof.patch', 'preload-source-proof.patch'):
            (root / name).write_bytes(patch)
        source = {'status': 'PREPARED_EXACT_OPT_IN_BENCHMARK_SOURCE', 'source_commit': c.SOURCE, 'source_tree': c.TREE,
            'original_file_count': 624, 'source_archive_sha256': 'e' * 64, 'original_source_files_sha256': c.SOURCE_FILE_MAP_SHA,
            'original_cargo_lock_sha256': c.CARGO_LOCK_SHA, 'lock_unchanged': True,
            'changed_files': ['Cargo.toml', 'src/task_runner.rs'], 'feature': {'name': c.FEATURE, 'default': False},
            'patch_sha256': c.sha(root / 'source-proof.patch'), 'patched_source_inventory_sha256': 'f' * 64}
        for name in ('source-proof.json', 'preload-source-proof.json'):
            c.save(root / name, source)
        c.save(root / 'source-archive.json', {'source_commit': c.SOURCE, 'source_tree': c.TREE, 'sha256': 'e' * 64, 'uploaded': False})
        manifest = {'format': 1, 'version': '0.4.0', 'target': 'x86_64-unknown-linux-gnu', 'platform': 'linux',
                    'arch': 'x64', 'file': 'decision-browser', 'sha256': 'b' * 64}
        build = {'status': 'PASS', 'source_commit': c.SOURCE, 'source_tree': c.TREE, 'original_source_file_count': 624,
            'target': manifest['target'], 'rustc_version': '1.100.0', 'expected_rustc_version': '1.100.0',
            'private_paths_absent': True, 'smoke_pass': True,
            'archive_filename': 'decision-browser-0.4.0-x86_64-unknown-linux-gnu.tar.gz', 'archive_sha256': 'a' * 64,
            'binary_sha256': 'b' * 64, 'bundle_manifest': manifest, 'source_patch_sha256': source['patch_sha256'],
            'overlay_source_proof_sha256': c.sha(root / 'source-proof.json'),
            'benchmark_feature': {'name': c.FEATURE, 'enabled': True, 'default': False, 'patch_sha256': source['patch_sha256'],
                'compile_args': ['--no-default-features', '--features', c.FEATURE], 'cargo_compiler_artifact_features': [c.FEATURE],
                'source_inventory_sha256': 'f' * 64}}
        c.save(root / 'build.json', build)
        product = {'reason': 'compiler-artifact', 'target': {'name': 'decision-browser'}, 'executable': '/build/owned/native',
                   'features': [c.FEATURE], 'profile': {'test': False}}
        (root / 'cargo-release.stdout').write_text(json.dumps(product) + '\n')
        (root / 'rustc-version.stdout').write_text('rustc 1.100.0 (synthetic)\nhost: x86_64-unknown-linux-gnu\n')
        for name, count in [('feature-tests', 5), ('feature-deadline-test', 1), ('default-deadline-test', 1)]:
            (root / (name + '.stdout')).write_text(f'{count} passed; 0 failed;\n')
        (root / 'package-smoke.stdout').write_text('installation, upgrade, recovery preview, uninstall and six-tool discovery passed\n')
        return build

    def test_build_chain_rejects_wrong_compiler_feature_and_patch(self):
        for defect in ('rustc', 'feature', 'patch'):
            with self.subTest(defect=defect), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary) / 'build'
                build = self.build_proof_fixture(root)
                verify_upload.build_chain(root)
                if defect == 'patch':
                    (root / 'source-proof.patch').write_text('changed source patch\n')
                else:
                    if defect == 'rustc':build['rustc_version'] = '1.100.1'
                    else:build['benchmark_feature']['cargo_compiler_artifact_features'] = []
                    (root / 'build.json').write_text(json.dumps(build) + '\n')
                with self.assertRaises(AssertionError):
                    verify_upload.build_chain(root)

    def evidence(self, root, selected='linux', failed=False):
        self.build_proof_fixture(root / 'build')
        names = ['source-archive', 'prepare-source', 'cargo-fetch', 'build-candidate', 'observer-venv', 'observer-install']
        names += [name for case in c.CASES for name in (case, case + '-replay')] + ['suite-replay']
        commands = []
        for index, name in enumerate(names):
            row = {'name': name, 'state': 'completed', 'attempts': 1, 'exit_code': 0, 'pid': 100 + index, 'argv': ['synthetic-only']}
            for stream in ('stdout', 'stderr'):
                path = root / (name + '.' + stream)
                path.write_bytes(b'original synthetic command output\n')
                row[stream] = {'original_sha256': c.sha(path), 'retained_sha256': c.sha(path), 'sanitized': False}
            commands.append(row)
        c.save(root / 'commands.json', commands)
        host = {'source_commit': c.SOURCE, 'source_tree': c.TREE, 'github_run_id': 1, 'github_sha': 'a' * 40,
                'platform': selected, 'job': c.PINS[selected]['job'], 'run_attempt': 1}
        c.save(root / 'run-started.json', host)
        c.save(root / 'source-guard.json', {'status': 'PASS_EXACT_TEXT_OVERLAY', 'transport_commit': 'a' * 40,
             'source_commit': c.SOURCE, 'source_tree': c.TREE, 'platform': selected})
        rows = []
        for name in c.CASES:
            path = root / 'cases' / name
            path.mkdir(parents=True)
            c.save(path / 'verification.json', {'status': 'PASS_NATIVE_INSTALLED_DB_STEP_CASE'})
            rows.append({'case': name, 'native_attempts': 1, 'state': 'completed', 'exit_code': 1 if failed and name == c.CASES[0] else 0,
                'replay_exit_code': 0, 'verified': not (failed and name == c.CASES[0]),
                'reported_native_status': 'PASS_NATIVE_INSTALLED_DB_STEP_CASE', 'verification_sha256': c.sha(path / 'verification.json')})
        c.save(root / 'shared-cleanup.json', {'owner_identity_verified': True, 'runtime_removed': True,
                                            'remaining_owned_processes': [], 'archives_uploaded': False})
        c.save(root / 'cases/suite-verification.json', {'status': 'PASS_NATIVE_INSTALLED_DB_STEP_SUITE'})
        suite = {'exit_code': 0, 'state': 'completed', 'verified': True, 'reported_status': 'PASS_NATIVE_INSTALLED_DB_STEP_SUITE',
                 'verification_sha256': c.sha(root / 'cases/suite-verification.json')}
        status = dict(host, suite_replay=suite, status='INCOMPLETE_HOSTED_INSTALLED_DB_STEP_CONTROLS' if failed else 'PASS_HOSTED_INSTALLED_DB_STEP_CONTROLS',
                      native_case_attempts=2, case_statuses=rows)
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
                self.assertEqual(run_cases.seal(root, {'status': 'PASS_HOSTED_INSTALLED_DB_STEP_CONTROLS', 'platform': 'linux'}), 1)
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
                   'GITHUB_JOB': c.PINS['linux']['job'], 'RUNNER_ENVIRONMENT': 'github-hosted',
                   'RUNNER_OS': 'Linux', 'RUNNER_ARCH': 'X64'}
            expected = names + [c.NAMESPACE + '/envelope-pins.json']
            def git(command, **kwargs):
                args = command[1:]
                if args == ['rev-parse', 'HEAD']:return 'a' * 40 + '\n'
                if args[0] == 'rev-list':return 'a' * 40 + ' ' + c.SOURCE + '\n'
                if args[0] == 'rev-parse':return c.TREE + '\n'
                if args[0] == 'diff':return ''.join('A\0' + name + '\0' for name in expected)
                if args[0] == 'status':return ''
                raise AssertionError(args)
            original_read_text = Path.read_text
            with patch.dict(os.environ, env, clear=True), patch.object(verify_source.platform, 'system', return_value='Linux'), patch.object(verify_source.platform, 'machine', return_value='x86_64'), patch.object(Path, 'read_text', lambda path, *args, **kwargs: 'ID=ubuntu\nVERSION_ID=22.04\n' if str(path) == '/etc/os-release' else original_read_text(path, *args, **kwargs)), patch.object(verify_source.subprocess, 'check_output', side_effect=git), patch.object(verify_source.os, 'getuid', return_value=501):
                self.assertEqual(verify_source.verify(root, 'linux')['status'], 'PASS_EXACT_TEXT_OVERLAY')
                expected.append('src/unpermitted.rs')
                with self.assertRaises(AssertionError):
                    verify_source.verify(root, 'linux')


if __name__ == '__main__':
    unittest.main()
