"""Bind exact native inputs, install privately and inspect configuration only."""
import argparse
import json
import os
from pathlib import Path, PurePosixPath
import platform
import shutil
import sys
import tarfile

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT / 'harness'))
import binding
import native_install


def extract_product(archive, assets):
    assert binding.sha(archive) == binding.ARCHIVE_SHA
    assert archive.stat().st_size == binding.ARCHIVE_BYTES
    with tarfile.open(archive, 'r:gz') as bundle:
        members = bundle.getmembers()
        assert 0 < len(members) <= 32 and sum(x.size for x in members) < 32 * 1024 * 1024
        assert len({item.name for item in members}) == len(members)
        for item in members:
            path = PurePosixPath(item.name)
            assert path.parts[0] == binding.BUNDLE and not path.is_absolute() and '..' not in path.parts
            assert '\\' not in item.name and (item.isdir() or item.isfile())
        for item in members:
            destination = assets / item.name
            if item.isdir():
                destination.mkdir(parents=True, exist_ok=True)
            else:
                destination.parent.mkdir(parents=True, exist_ok=True)
                with bundle.extractfile(item) as source, destination.open('xb') as output:
                    shutil.copyfileobj(source, output)
                destination.chmod(0o700 if item.name.endswith('/bin/decision-browser') else 0o600)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--archive', type=Path, required=True)
    parser.add_argument('--codex', type=Path, required=True)
    parser.add_argument('--fixture-helper', type=Path, required=True)
    parser.add_argument('--chrome', type=Path)
    args = parser.parse_args()
    assert platform.system() == 'Linux' and platform.machine() == 'x86_64'
    os_release = platform.freedesktop_os_release()
    assert (os_release['ID'], os_release['VERSION_ID']) == ('ubuntu', '22.04')
    assert not os.environ.get('GH_TOKEN') and not os.environ.get('GITHUB_TOKEN')
    binding.verify_sources()
    archive = args.archive.resolve(strict=True)
    codex = args.codex.resolve(strict=True)
    helper = args.fixture_helper.resolve(strict=True)
    assert binding.sha(codex) == binding.CODEX_SHA
    elf = helper.read_bytes()[:20]
    assert elf[:6] == b'\x7fELF\x02\x01' and elf[18:20] == b'\x3e\x00'
    assets = ROOT / 'assets'
    assets.mkdir()
    extract_product(archive, assets)
    shutil.copyfile(archive, binding.ARCHIVE)
    assert binding.sha(binding.BINARY) == binding.BINARY_SHA
    shutil.copyfile(helper, ROOT / 'harness/fixture-helper')
    (ROOT / 'harness/fixture-helper').chmod(0o700)
    chrome = args.chrome.resolve(strict=True) if args.chrome else None
    inputs = {'status': 'LINUX_NATIVE_INPUTS_BOUND', 'source_commit': binding.SOURCE, 'source_tree': binding.TREE,
              'host': {'system': platform.system(), 'machine': platform.machine(),
                       'os_id': os_release['ID'], 'os_version_id': os_release['VERSION_ID']},
              'product_archive_sha256': binding.sha(binding.ARCHIVE), 'product_binary_sha256': binding.sha(binding.BINARY),
              'codex_release': 'openai/codex@rust-v0.175.0', 'codex_binary': str(codex),
              'codex_binary_sha256': binding.sha(codex),
              'fixture_binary_sha256': binding.sha(ROOT / 'harness/fixture-helper'),
              'fixture_build_sources_sha256': {str(p.relative_to(ROOT / 'fixture')): binding.sha(p)
                                              for p in (ROOT / 'fixture').rglob('*') if p.is_file()},
              'chrome_binary': str(chrome) if chrome else None,
              'chrome_binary_sha256': binding.sha(chrome) if chrome else None,
              'purpose': 'Readiness only; native interactive confirmation remains pending'}
    (ROOT / 'runtime-inputs.json').write_text(json.dumps(inputs, indent=2) + '\n')
    installed = ROOT / 'isolated-registration'
    installed.mkdir()
    proof = native_install.provision(installed, binding.BINARY, codex)
    native_install.uninstall(installed, binding.BINARY)
    proof['private_registration_uninstalled'] = True
    (ROOT / 'install-readiness.json').write_text(json.dumps(proof, indent=2) + '\n')
    print('Exact native install and own-config read-only inventory verified; no MCP or TUI started')


if __name__ == '__main__':
    main()
