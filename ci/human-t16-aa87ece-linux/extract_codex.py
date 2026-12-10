"""Extract the exact official native Codex CLI without executing it."""
import json
from pathlib import Path, PurePosixPath
import shutil
import sys
import tarfile

sys.path.insert(0, str(Path(__file__).resolve().parent / 'harness'))
import binding


def extract(archive, executable):
    assert archive.stat().st_size == binding.CODEX_ARCHIVE_BYTES
    assert binding.sha(archive) == binding.CODEX_ARCHIVE_SHA
    with tarfile.open(archive, 'r:gz') as source:
        members = source.getmembers()
        assert 0 < len(members) <= 8
        for item in members:
            path = PurePosixPath(item.name)
            assert not path.is_absolute() and '..' not in path.parts and '\\' not in item.name
            assert item.isdir() or item.isfile()
        binary, = [item for item in members if item.isfile()
                   and PurePosixPath(item.name).name in {'codex-x86_64-unknown-linux-musl', 'codex'}]
        assert 0 < binary.size <= 512 * 1024 * 1024
        with source.extractfile(binary) as src, executable.open('xb') as dst:
            shutil.copyfileobj(src, dst)
    executable.chmod(0o700)
    assert binding.sha(executable) == binding.CODEX_SHA
    return {'release': 'openai/codex@rust-v0.175.0', 'archive_sha256': binding.CODEX_ARCHIVE_SHA,
            'archive_bytes': binding.CODEX_ARCHIVE_BYTES, 'binary_sha256': binding.CODEX_SHA}


if __name__ == '__main__':
    archive, executable, receipt = map(Path, sys.argv[1:])
    receipt.write_text(json.dumps(extract(archive, executable), indent=2) + '\n')
