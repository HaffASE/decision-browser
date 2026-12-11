#!/usr/bin/env python3
"""Offline corroboration of retained T18 records, with explicit observability limits."""
import argparse
from datetime import datetime
import importlib.util
import json
from pathlib import Path, PurePosixPath
import re

import observer_adapter

OWN = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location('candidate_t18', OWN / 't18.py')
helper = importlib.util.module_from_spec(spec)
spec.loader.exec_module(helper)


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def document(path):
    return json.loads(helper.read(path))


def metadata(manifest):
    require(manifest['schema_version'] == 1 and manifest['source_commit'] == helper.COMMIT
            and manifest['wrapper_sha256'] == helper.WRAPPER and manifest['route_configuration'] == helper.ROUTES,
            'manifest_candidate_changed')
    system = manifest['platform']
    require(system in ('linux', 'macos') and manifest['architecture'] == ('x86_64' if system == 'linux' else 'aarch64'),
            'manifest_platform_changed')
    require(isinstance(manifest['campaign_id'], str) and re.fullmatch(r'[a-zA-Z0-9_-]{1,80}', manifest['campaign_id']),
            'campaign_id_invalid')
    for name, expected in helper.ASSET_HASHES[system].items():
        require(manifest[name]['sha256'] == expected, 'manifest_asset_changed')
    for name, expected in helper.FIXTURES.items():
        require(manifest['fixtures'][name]['sha256'] == expected, 'manifest_fixture_changed')
    return system


def checked_files(root, receipt):
    for path in root.rglob('*'):
        require(not path.is_symlink(), 'symlink_in_evidence')
    actual = {path.relative_to(root).as_posix() for path in root.rglob('*') if path.is_file()}
    require(actual == set(receipt['evidence_sha256']) | {'receipt.json'}, 'evidence_inventory_changed')
    for name, digest in receipt['evidence_sha256'].items():
        path = PurePosixPath(name)
        require(not path.is_absolute() and path.parts and '..' not in path.parts and '.' not in path.parts
                and path.as_posix() == name and '\\' not in name and helper.HASH.fullmatch(digest), 'unsafe_evidence_reference')
        require(helper.sha(helper.read(root.joinpath(*path.parts))) == digest, 'evidence_bytes_changed')


def verify_one(root):
    root = root.resolve(strict=True)
    receipt = document(root / 'receipt.json')
    manifest = document(root / 'manifest.json')
    system = metadata(manifest)
    require(receipt['schema_version'] == 1 and receipt['kind'] == 't18_platform'
            and receipt['source_commit'] == helper.COMMIT and receipt['campaign_id'] == manifest['campaign_id']
            and receipt['platform'] == receipt['host']['platform'] == system
            and receipt['architecture'] == receipt['host']['architecture'] == manifest['architecture'], 'receipt_provenance_changed')
    require(receipt['manifest_sha256'] == helper.sha(helper.read(root / 'manifest.json')), 'receipt_manifest_changed')
    checked_files(root, receipt)
    expected = document(OWN / 'expected-candidate.json')
    require(expected['source_commit'] == helper.COMMIT and expected['wrapper_sha256'] == helper.WRAPPER, 'trusted_candidate_changed')
    # This source is hash-pinned separately in the preparation receipt.
    corpus_path = OWN / 'cases.json'
    require(helper.sha(helper.read(corpus_path)) == helper.FIXTURES['cases'], 'trusted_corpus_changed')
    corpus = document(corpus_path)['cases']
    case = next(item for item in corpus if item['name'] == helper.CASE)
    policy = observer_adapter.load_policy(root / 'observer-contract.json', system)
    require(receipt['observer_contract_sha256'] == helper.sha(helper.read(root / 'observer-contract.json')), 'observer_contract_changed')
    outcomes = []
    previous_end = datetime.fromisoformat(receipt['started_at'])
    for route, index in helper.schedule(system):
        stem = f't18-{route}-products-{index}'
        command = document(root / (stem + '.command.json'))
        require(command['route'] == route and command['attempt'] == index and command['safety_stop'] is None,
                'attempt_identity_changed')
        start = datetime.fromisoformat(command['started_at'])
        end = datetime.fromisoformat(command['ended_at'])
        require(previous_end <= start <= end <= datetime.fromisoformat(receipt['ended_at']), 'attempt_order_changed')
        previous_end = end
        command['stderr'] = helper.read(root / (stem + '.stderr.log'))
        records = helper.records(helper.read(root / (stem + '.jsonl')), True)
        outcome = helper.validate(records, route, index, manifest, case, command, root / (stem + '-artifacts'))
        outcome['observation'] = observer_adapter.verify_retained(root, stem, command, manifest, policy)
        outcomes.append(outcome)
    require(len({item['run_id'] for item in outcomes}) == len(outcomes), 'duplicate_run_identity')
    require(receipt['complete'] is True and receipt['completeness'] == 'COMPLETE' and receipt['stop_reason'] is None
            and receipt['outcomes'] == outcomes and receipt['missing_keys'] == []
            and receipt['expected_attempts'] == receipt['structurally_complete_records'] == len(outcomes)
            and receipt['confirmed_first_attempts'] == sum(item['confirmed'] for item in outcomes), 'receipt_disagrees')
    observation_complete = all(item['observation']['observation_complete']
        and (not item['confirmed'] or item['observation'].get('exact_destination_observed') is True) for item in outcomes)
    qualification = 'PASS' if observation_complete and all(item['confirmed'] for item in outcomes) else 'INCOMPLETE'
    require(receipt['qualification'] == qualification and receipt['observability_complete'] == observation_complete,
            'qualification_or_observability_changed')
    return {'source_commit': helper.COMMIT, 'platform': system, 'campaign_id': manifest['campaign_id'],
            'receipt_sha256': helper.sha(helper.read(root / 'receipt.json')), 'receipt': receipt,
            'outcomes': outcomes, 'qualification': qualification}


def verify(root, linux_root=None):
    current = verify_one(root)
    outcomes = list(current['outcomes'])
    if current['platform'] == 'macos':
        require(linux_root is not None, 'linux_evidence_required')
        linux = verify_one(linux_root)
        require(linux['platform'] == 'linux' and linux['campaign_id'] == current['campaign_id'], 'linux_campaign_changed')
        require(datetime.fromisoformat(linux['receipt']['ended_at']) <= datetime.fromisoformat(current['receipt']['started_at']),
                'linux_must_precede_macos')
        outcomes = linux['outcomes'] + outcomes
    else:
        require(linux_root is None, 'unexpected_linux_evidence')
    require(len({item['run_id'] for item in outcomes}) == len(outcomes), 'cross_platform_duplicate_run')
    return {'status': 'PASS_RETAINED_EVIDENCE', 'source_commit': helper.COMMIT,
            'platform': current['platform'], 'campaign_id': current['campaign_id'],
            'structurally_complete_records': len(outcomes), 'confirmed_first_attempts': sum(row['confirmed'] for row in outcomes),
            'qualification': 'PASS' if all(row['confirmed'] and row['observation']['observation_complete'] and row['observation'].get('exact_destination_observed') is True for row in outcomes) else 'INCOMPLETE',
            'observability_complete': all(row['observation']['observation_complete'] and (not row['confirmed'] or row['observation'].get('exact_destination_observed') is True) for row in outcomes), 'full_t18_acceptance': 'PENDING_INDEPENDENT_ACCEPTANCE',
            'evidence_boundaries': ['original outcome retained separately from passive witness',
                                    'acknowledged native press/release is not a trusted DOM click-handler count', 'public external effect unknown'],
            'receipt_sha256': current['receipt_sha256']}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--evidence', type=Path, required=True)
    parser.add_argument('--linux-evidence', type=Path)
    parser.add_argument('--output', type=Path, required=True)
    arguments = parser.parse_args()
    result = verify(arguments.evidence, arguments.linux_evidence)
    helper.save(arguments.output, result)
    print(json.dumps({key: result[key] for key in ('status', 'structurally_complete_records', 'qualification', 'full_t18_acceptance')}))


if __name__ == '__main__':
    main()
