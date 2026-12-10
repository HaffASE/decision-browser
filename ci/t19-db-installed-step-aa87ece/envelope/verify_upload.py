"""Verify official upload integrity and original envelope claims, without executing native code."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import stat
import tempfile
import zipfile

from ci_contract import BRANCH, CARGO_LOCK_SHA, CASES, FEATURE, PINS, REPOSITORY, SOURCE, SOURCE_FILE_MAP_SHA, TREE, artifact_name, build_chain, command_chain, inventory, read, relative, save, sha
from run_cases import MARKER


def metadata(run, jobs, artifacts, *, selected, run_id, job_id, artifact_id, commit, zip_sha256):
    assert re.fullmatch('[a-f0-9]{40}', commit) and re.fullmatch('[a-f0-9]{64}', zip_sha256)
    assert run['id'] == run_id and run['head_sha'] == commit and run['head_branch'] == BRANCH
    assert run['repository']['full_name'] == REPOSITORY and run['event'] == 'push' and run['run_attempt'] == 1
    assert run['status'] == 'completed' and run['conclusion'] in ('success', 'failure', 'cancelled', 'timed_out')
    job, = [row for row in jobs['jobs'] if row['id'] == job_id]
    assert job['run_id'] == run_id and job['name'] == PINS[selected]['job'] and job['status'] == 'completed'
    assert job['conclusion'] in ('success', 'failure', 'cancelled', 'timed_out')
    artifact, = [row for row in artifacts['artifacts'] if row['id'] == artifact_id]
    assert artifact['name'] == artifact_name(selected, run_id) and artifact['expired'] is False
    assert artifact['workflow_run']['id'] == run_id and artifact['workflow_run']['head_sha'] == commit
    assert artifact['digest'] == 'sha256:' + zip_sha256
    return job, artifact


def unpack(archive, output):
    with zipfile.ZipFile(archive) as source:
        entries = source.infolist()
        assert 0 < len(entries) <= 1024 and len({entry.filename.rstrip('/') for entry in entries}) == len(entries)
        assert sum(entry.file_size for entry in entries) <= 128 * 1024 * 1024
        for entry in entries:
            name = relative(entry.filename.rstrip('/'))
            kind = stat.S_IFMT(entry.external_attr >> 16)
            assert kind in (0, stat.S_IFDIR if entry.is_dir() else stat.S_IFREG)
            assert not entry.flag_bits & 1 and entry.file_size <= 16 * 1024 * 1024
            target = output.joinpath(*name.parts)
            if entry.is_dir():
                target.mkdir(parents=True, exist_ok=True)
            else:
                target.parent.mkdir(parents=True, exist_ok=True)
                with target.open('xb') as stream:
                    stream.write(source.read(entry))


def marker(log):
    assert log.is_file() and not log.is_symlink() and log.stat().st_size <= 64 * 1024 * 1024
    values = []
    for line in log.read_text().splitlines():
        if MARKER + ' ' not in line:
            continue
        suffix = line.split(MARKER + ' ', 1)[1]
        try:
            values.append(json.loads(suffix))
        except ValueError:
            continue
    assert len(values) == 1, 'missing_or_repeated_final_marker'
    return values[0]


def verify(archive, log, *, selected, run, jobs, artifacts, run_id, job_id, artifact_id, commit, zip_sha256):
    job, official = metadata(run, jobs, artifacts, selected=selected, run_id=run_id,
        job_id=job_id, artifact_id=artifact_id, commit=commit, zip_sha256=zip_sha256)
    assert archive.is_file() and not archive.is_symlink() and archive.stat().st_size == official['size_in_bytes']
    assert 0 < archive.stat().st_size <= 128 * 1024 * 1024 and sha(archive) == zip_sha256
    terminal = marker(log)
    with tempfile.TemporaryDirectory(prefix='jev-step-upload-') as temporary:
        root = Path(temporary)
        unpack(archive, root)
        retained = inventory(root)
        status, started = read(root / 'evidence-status.json'), read(root / 'run-started.json')
        assert status['source_commit'] == started['source_commit'] == SOURCE
        assert status['source_tree'] == started['source_tree'] == TREE
        assert status['github_run_id'] == started['github_run_id'] == run_id
        assert status['github_sha'] == started['github_sha'] == commit
        assert status['platform'] == started['platform'] == selected
        assert status['job'] == started['job'] == PINS[selected]['job']
        assert status['run_attempt'] == started['run_attempt'] == 1
        assert terminal == {'status': status['status'], 'platform': selected,
            'evidence_status_sha256': sha(root / 'evidence-status.json'), 'inventory_sha256': sha(root / 'SHA256SUMS')}
        guard = read(root / 'source-guard.json')
        assert guard['status'] == 'PASS_EXACT_TEXT_OVERLAY' and guard['transport_commit'] == commit
        assert guard['source_commit'] == SOURCE and guard['source_tree'] == TREE and guard['platform'] == selected
        cases = status.get('case_statuses', [])
        assert status['status'] in ('PASS_HOSTED_INSTALLED_DB_STEP_CONTROLS', 'INCOMPLETE_HOSTED_INSTALLED_DB_STEP_CONTROLS')
        reported_complete = status['status'] == 'PASS_HOSTED_INSTALLED_DB_STEP_CONTROLS'
        if reported_complete:
            build = build_chain(root / 'build')
            command_chain(root)
            assert job['conclusion'] == 'success'
            assert [row['case'] for row in cases] == list(CASES)
            assert all(row['native_attempts'] == 1 and row['exit_code'] == row['replay_exit_code'] == 0
                       and row['state'] == 'completed' and row['verified'] is True for row in cases)
            assert not status['hygiene']['excluded'] and not status['hygiene']['private_path_redactions']
            assert status['native_case_attempts'] == 2
            for row in cases:
                proof = root / 'cases' / row['case'] / 'verification.json'
                assert sha(proof) == row['verification_sha256']
                assert read(proof)['status'] == row['reported_native_status'] == 'PASS_NATIVE_INSTALLED_DB_STEP_CASE'
            suite = status['suite_replay']
            assert suite['verified'] is True and suite['exit_code'] == 0 and suite['state'] == 'completed'
            suite_path = root / 'cases/suite-verification.json'
            assert sha(suite_path) == suite['verification_sha256']
            assert read(suite_path)['status'] == suite['reported_status'] == 'PASS_NATIVE_INSTALLED_DB_STEP_SUITE'
            cleanup = read(root / 'shared-cleanup.json')
            assert cleanup['owner_identity_verified'] is True and cleanup['runtime_removed'] is True
            assert cleanup['remaining_owned_processes'] == [] and cleanup['archives_uploaded'] is False
        else:
            assert job['conclusion'] != 'success', 'failed_envelope_job_cannot_report_success'
        return {'status': 'OFFICIAL_UPLOAD_INTEGRITY_VERIFIED', 'source_commit': SOURCE, 'source_tree': TREE,
                'platform': selected, 'github_run_id': run_id, 'github_job_id': job_id, 'github_artifact_id': artifact_id,
                'ci_commit': commit, 'official_zip_sha256': zip_sha256, 'official_job_log_sha256': sha(log),
                'retained_files_checked': len(retained), 'reported_native_complete': reported_complete,
                'original_job_conclusion': job['conclusion'], 'original_envelope': status,
                'native_semantic_replay_performed_by_this_verifier': False,
                'required_next_check': 'Replay probe/verify_installed.py for each original retained case and the complete --suite; rerun build_chain on the retained build directory.',
                'scored_t19_trials': 0, 'paid_calls': 0}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('zip', 'job-log', 'run-json', 'jobs-json', 'artifacts-json', 'output'):
        parser.add_argument('--' + name, type=Path, required=True)
    for name in ('run-id', 'job-id', 'artifact-id'):
        parser.add_argument('--' + name, type=int, required=True)
    parser.add_argument('--platform', choices=PINS, required=True)
    parser.add_argument('--ci-commit', required=True)
    parser.add_argument('--zip-sha256', required=True)
    args = parser.parse_args()
    result = verify(args.zip, args.job_log, selected=args.platform, run=read(args.run_json), jobs=read(args.jobs_json),
        artifacts=read(args.artifacts_json), run_id=args.run_id, job_id=args.job_id, artifact_id=args.artifact_id,
        commit=args.ci_commit, zip_sha256=args.zip_sha256)
    save(args.output, result)
    print(json.dumps({'status': result['status'], 'reported_native_complete': result['reported_native_complete']}, sort_keys=True))
