"""Exact official Ubuntu inputs and source-bound, natively built fixture host."""
import hashlib
import json
from pathlib import Path
import tarfile

ROOT = Path(__file__).resolve().parent.parent
SOURCE = 'a9186eacd030a05df1454b109f681ff46ef59059'
TREE = '539667a1988382c7eca5328990063c5ec288cd3f'
ARCHIVE_SHA = 'f56e60a028fa9732bba96913ab7612b88fc624afbc0a0de7a061e74328260fc0'
ARCHIVE_BYTES = 2948855
BINARY_SHA = 'bd65a904b301a584a85942976fcd839923130e576123dbe204068e21d8f50755'
CODEX_SHA = 'fa832e9d70ff4dd36ae29ac1fa3bfa58f37d4a54e5c0ebfa7b05829bdadf28b0'
CODEX_ARCHIVE_SHA = '9ed2110b4f0a2792faa7ee5a6bec2c56c14204470affbdef0f03c4c184299c42'
CODEX_ARCHIVE_BYTES = 117338284
FROZEN_MANIFEST_SHA = '60e6acc5b83bef7835bd3bac7f56e32450f59874bf9c863af77c3ada7759cb7b'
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
