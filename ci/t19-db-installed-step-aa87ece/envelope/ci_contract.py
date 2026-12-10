"""Frozen administrative contract for the hosted installed DB step-control job."""
import hashlib
import json
from pathlib import Path, PurePosixPath
import re

SOURCE = 'aa87ece2878ded0b08362456d49e79d7a4ffd799'
TREE = '7b18e392343d29fada3923189b6623b280e08cb1'
REPOSITORY = 'HaffASE/decision-browser'
BRANCH = 'codex/t19-db-installed-step-aa87ece-v2-keyless-20261210'
REF = 'refs/heads/' + BRANCH
WORKFLOW = '.github/workflows/t19-db-installed-step-aa87ece-keyless.yml'
NAMESPACE = 'ci/t19-db-installed-step-aa87ece'
CASES = ('ordinary_below', 'diagnostic_boundary')
FEATURE = 'benchmark-step-limit'
SOURCE_FILE_MAP_SHA = 'e23da9b076a4a0e1d94642a623a19ae6eef2917e0da8d1ed46f4a209b4450870'
CARGO_LOCK_SHA = '833f769103c0bc5ec9bd2c60d86094b3ef7d7dcaa7afcc927ce075d06a181898'
VERSION = '160.0.8195.19'
PINS = {
 'linux': {'job': 't19-db-installed-step-linux-amd64', 'runner': 'ubuntu-22.04', 'system': 'Linux', 'machine': 'x86_64',
           'runner_os': 'Linux', 'runner_arch': 'X64',
           'archive_sha256': 'ba295919382ff9695960754ef033405f1143183b7e2801aeafa73371850e7e88',
           'binary_sha256': 'eee6647fcd39aee31cbc3e343fc9bf36193baf72d7d984bd6cbf4d131711fcf9'},

}


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def save(path, value):
    with path.open('x') as stream:
        json.dump(value, stream, indent=2, sort_keys=True)
        stream.write('\n')


def read(path):
    assert path.is_file() and not path.is_symlink() and path.stat().st_size <= 16 * 1024 * 1024
    return json.loads(path.read_bytes())


def relative(name):
    assert isinstance(name, str) and name and '\\' not in name
    assert all(32 <= ord(char) < 127 for char in name)
    path = PurePosixPath(name)
    assert not path.is_absolute() and all(part not in ('', '.', '..') for part in name.split('/'))
    return path


def evidence_name(platform):
    assert platform in PINS
    return 't19-db-installed-step-' + platform + '-evidence'


def artifact_name(platform, run_id):
    assert platform in PINS and type(run_id) is int and run_id > 0
    return f't19-db-installed-step-{platform}-aa87ece-{run_id}-1'


def inventory(root):
    entries = {}
    for line in (root / 'SHA256SUMS').read_text().splitlines():
        digest, name = line.split('  ', 1)
        relative(name)
        assert re.fullmatch('[a-f0-9]{64}', digest) and name not in entries
        path = root.joinpath(*PurePosixPath(name).parts)
        assert path.resolve(strict=True).is_relative_to(root.resolve(strict=True)) and not path.is_symlink()
        assert sha(path) == digest
        entries[name] = digest
    paths = list(root.rglob('*'))
    assert all(not path.is_symlink() for path in paths)
    assert {str(path.relative_to(root)) for path in paths if path.is_file()} == set(entries) | {'SHA256SUMS'}
    return entries

def build_chain(root):
    build = read(root / 'build.json')
    source = read(root / 'source-proof.json')
    preload = read(root / 'preload-source-proof.json')
    archive = read(root / 'source-archive.json')
    assert build['status'] == 'PASS' and build['source_commit'] == SOURCE and build['source_tree'] == TREE
    assert build['original_source_file_count'] == 624 and build['target'] == 'x86_64-unknown-linux-gnu'
    assert build['rustc_version'] == build['expected_rustc_version'] == '1.100.0'
    assert build['private_paths_absent'] is True and build['smoke_pass'] is True
    assert build['archive_filename'] == 'decision-browser-0.4.0-x86_64-unknown-linux-gnu.tar.gz'
    assert all(re.fullmatch('[a-f0-9]{64}', build[key]) for key in ('archive_sha256', 'binary_sha256'))
    assert build['bundle_manifest'] == {'format': 1, 'version': '0.4.0', 'target': build['target'],
        'platform': 'linux', 'arch': 'x64', 'file': 'decision-browser', 'sha256': build['binary_sha256']}
    feature = build['benchmark_feature']
    assert feature['name'] == FEATURE and feature['enabled'] is True and feature['default'] is False
    assert feature['compile_args'] == ['--no-default-features', '--features', FEATURE]
    assert feature['cargo_compiler_artifact_features'] == [FEATURE]
    assert sha(root / 'source-proof.json') == build['overlay_source_proof_sha256']
    assert sha(root / 'source-proof.patch') == source['patch_sha256'] == build['source_patch_sha256'] == feature['patch_sha256']
    assert sha(root / 'preload-source-proof.patch') == preload['patch_sha256'] == source['patch_sha256']
    assert archive['source_commit'] == SOURCE and archive['source_tree'] == TREE and archive['uploaded'] is False
    for proof in (source, preload):
        assert proof['status'] == 'PREPARED_EXACT_OPT_IN_BENCHMARK_SOURCE'
        assert proof['source_commit'] == SOURCE and proof['source_tree'] == TREE and proof['original_file_count'] == 624
        assert proof['source_archive_sha256'] == archive['sha256']
        assert proof['original_source_files_sha256'] == SOURCE_FILE_MAP_SHA
        assert proof['original_cargo_lock_sha256'] == CARGO_LOCK_SHA and proof['lock_unchanged'] is True
        assert proof['changed_files'] == ['Cargo.toml', 'src/task_runner.rs']
        assert proof['feature'] == {'name': FEATURE, 'default': False}
        assert proof['patched_source_inventory_sha256'] == feature['source_inventory_sha256']
    rows = [json.loads(line) for line in (root / 'cargo-release.stdout').read_text().splitlines() if line.startswith('{')]
    product, = [row for row in rows if row.get('reason') == 'compiler-artifact'
                and row.get('target', {}).get('name') == 'decision-browser' and row.get('executable')]
    assert product['features'] == [FEATURE] and product['profile']['test'] is False
    rustc = (root / 'rustc-version.stdout').read_text()
    assert rustc.startswith('rustc 1.100.0 ') and '\nhost: x86_64-unknown-linux-gnu\n' in rustc
    for name, expected in [('feature-tests', '5 passed; 0 failed;'), ('feature-deadline-test', '1 passed; 0 failed;'),
                           ('default-deadline-test', '1 passed; 0 failed;')]:
        assert expected in (root / (name + '.stdout')).read_text()
    assert 'installation, upgrade, recovery preview, uninstall and six-tool discovery passed' in (root / 'package-smoke.stdout').read_text()
    return build



def command_chain(root):
    expected = ['source-archive', 'prepare-source', 'cargo-fetch', 'build-candidate', 'observer-venv', 'observer-install']
    expected += [name for case in CASES for name in (case, case + '-replay')]
    expected += ['suite-replay']
    commands = read(root / 'commands.json')
    assert [row['name'] for row in commands] == expected
    for row in commands:
        assert row['state'] == 'completed' and row['attempts'] == 1 and row['exit_code'] == 0
        assert type(row['pid']) is int and row['pid'] > 1 and isinstance(row['argv'], list) and row['argv']
        for stream in ('stdout', 'stderr'):
            proof = row[stream]
            assert sha(root / (row['name'] + '.' + stream)) == proof['retained_sha256']
            assert re.fullmatch('[a-f0-9]{64}', proof['original_sha256']) and type(proof['sanitized']) is bool
            if not proof['sanitized']:
                assert proof['original_sha256'] == proof['retained_sha256']
    return commands
