"""Frozen administrative contract for the two hosted native step-control jobs."""
import hashlib
import json
from pathlib import Path, PurePosixPath
import re

SOURCE = 'aa87ece2878ded0b08362456d49e79d7a4ffd799'
TREE = '7b18e392343d29fada3923189b6623b280e08cb1'
REPOSITORY = 'HaffASE/decision-browser'
BRANCH = 'codex/t19-jev-step-native-aa87ece-keyless-v2-20261210'
REF = 'refs/heads/' + BRANCH
WORKFLOW = '.github/workflows/t19-jev-step-native-aa87ece-keyless.yml'
NAMESPACE = 'ci/t19-jev-step-native-aa87ece'
CASES = ('stock_below', 'metered_below', 'metered_boundary')
VERSION = '160.0.8195.19'
PINS = {
 'linux': {'job': 't19-jev-step-linux-amd64', 'runner': 'ubuntu-22.04', 'system': 'Linux', 'machine': 'x86_64',
           'runner_os': 'Linux', 'runner_arch': 'X64',
           'archive_sha256': 'ba295919382ff9695960754ef033405f1143183b7e2801aeafa73371850e7e88',
           'binary_sha256': 'eee6647fcd39aee31cbc3e343fc9bf36193baf72d7d984bd6cbf4d131711fcf9'},
 'macos': {'job': 't19-jev-step-macos-arm64', 'runner': 'macos-15', 'system': 'Darwin', 'machine': 'arm64',
           'runner_os': 'macOS', 'runner_arch': 'ARM64',
           'archive_sha256': '37691c711e0ed456563003c0cb073508ad9785b5f79b2485c0a83c0df98e0a0b',
           'binary_sha256': '8ea845f35af88a28249d24ec69fd0822a9d1cba79a6f351ae4e26d16dab7e7cb'},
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
    return 't19-jev-step-' + platform + '-evidence'


def artifact_name(platform, run_id):
    assert platform in PINS and type(run_id) is int and run_id > 0
    return f't19-jev-step-{platform}-aa87ece-{run_id}-1'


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
