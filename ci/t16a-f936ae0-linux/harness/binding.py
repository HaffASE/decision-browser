"""Exact official Ubuntu inputs and source-bound, natively built fixture host."""
import hashlib
import json
from pathlib import Path
import tarfile

ROOT = Path(__file__).resolve().parent.parent
SOURCE = 'f936ae02488c2540cd3931f57ba6a176701bfa30'
TREE = 'c5dbaafb63655e339c0dab0fecfec4a82d377547'
ARCHIVE_SHA = '48226d0211dc77eb5ba8f56d33a210128576e457def85a98a511d7077e0a9855'
ARCHIVE_BYTES = 2949688
BINARY_SHA = '056c1d258e62b3021da56f5fec37a4316bbdaf0387a0c4f59ce594fdc93bbf5f'
CODEX_SHA = 'fa832e9d70ff4dd36ae29ac1fa3bfa58f37d4a54e5c0ebfa7b05829bdadf28b0'
CODEX_ARCHIVE_SHA = '9ed2110b4f0a2792faa7ee5a6bec2c56c14204470affbdef0f03c4c184299c42'
CODEX_ARCHIVE_BYTES = 117338284
FROZEN_MANIFEST_SHA = 'a7840bc3fdf94edb7ee646461261557c6d72eb80708ce627ea921a06d3521c39'
BUNDLE = 'decision-browser-0.4.0-x86_64-unknown-linux-gnu'
ARCHIVE = ROOT / 'assets' / (BUNDLE + '.tar.gz')
BINARY = ROOT / 'assets' / BUNDLE / 'bin/decision-browser'


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def runtime():
    return json.loads((ROOT / 'runtime-inputs.json').read_text())


FIXTURE_SHA = runtime()['fixture_binary_sha256'] if (ROOT / 'runtime-inputs.json').is_file() else None


def codex_binary():
    return Path(runtime()['codex_binary']).resolve(strict=True)


def chrome_binary():
    data = runtime()
    executable = Path(data['chrome_binary']).resolve(strict=True)
    assert sha(executable) == data['chrome_binary_sha256']
    return str(executable)


def verify_sources():
    assert sha(ROOT / 'frozen-sources.json') == FROZEN_MANIFEST_SHA
    frozen = json.loads((ROOT / 'frozen-sources.json').read_text())
    assert frozen['source_commit'] == SOURCE and frozen['source_tree'] == TREE
    for entry in frozen['files']:
        data = (ROOT / 'fixture/frozen' / entry['path']).read_bytes()
        assert hashlib.sha256(data).hexdigest() == entry['sha256']
        assert hashlib.sha1(f'blob {len(data)}\0'.encode() + data).hexdigest() == entry['git_blob']
    return frozen


def verify_binding():
    frozen = verify_sources()
    data = runtime()
    assert data['status'] == 'LINUX_NATIVE_INPUTS_BOUND'
    assert data['source_commit'] == SOURCE and data['source_tree'] == TREE
    assert data['product_archive_sha256'] == sha(ARCHIVE) == ARCHIVE_SHA
    assert ARCHIVE.stat().st_size == ARCHIVE_BYTES
    assert data['product_binary_sha256'] == sha(BINARY) == BINARY_SHA
    assert data['codex_binary_sha256'] == sha(codex_binary()) == CODEX_SHA
    assert data['codex_release'] == 'openai/codex@rust-v0.175.0'
    assert data['fixture_binary_sha256'] == sha(ROOT / 'harness/fixture-helper') == FIXTURE_SHA
    assert data['fixture_build_sources_sha256'] == {
        str(p.relative_to(ROOT / 'fixture')): sha(p)
        for p in (ROOT / 'fixture').rglob('*') if p.is_file()
    }
    with tarfile.open(ARCHIVE, 'r:gz') as package:
        binary = package.extractfile(BUNDLE + '/bin/decision-browser')
        assert hashlib.sha256(binary.read()).hexdigest() == BINARY_SHA
    return frozen
