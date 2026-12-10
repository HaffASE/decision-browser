"""Fail closed unless the create-only hosted transport adds its exact text overlay."""
import argparse
import os
from pathlib import Path
import platform
import subprocess

from ci_contract import NAMESPACE, PINS, REF, REPOSITORY, SOURCE, TREE, WORKFLOW, read, relative, sha


def verify(repo, selected):
    env = os.environ
    pin = PINS[selected]
    event = read(Path(env['GITHUB_EVENT_PATH']))
    assert env['GITHUB_REPOSITORY'] == REPOSITORY and env['GITHUB_EVENT_NAME'] == 'push'
    assert env['GITHUB_REF'] == event['ref'] == REF and env['GITHUB_RUN_ATTEMPT'] == '1'
    assert event['before'] == '0' * 40 and event['after'] == env['GITHUB_SHA'] and event['forced'] is False
    assert env['GITHUB_JOB'] == pin['job'] and env['RUNNER_ENVIRONMENT'] == 'github-hosted'
    assert env['RUNNER_OS'] == pin['runner_os'] and env['RUNNER_ARCH'] == pin['runner_arch']
    assert platform.system() == pin['system'] and platform.machine() == pin['machine'] and os.getuid() != 0
    if selected == 'linux':
        release = dict(line.split('=', 1) for line in Path('/etc/os-release').read_text().splitlines() if '=' in line)
        assert release['ID'].strip('"') == 'ubuntu' and release['VERSION_ID'].strip('"') == '22.04'
    else:
        assert platform.mac_ver()[0].split('.')[0] == '15'

    def git(*args):
        return subprocess.check_output(['git', *args], cwd=repo, text=True)

    head = env['GITHUB_SHA']
    assert git('rev-parse', 'HEAD').strip() == head
    assert git('rev-list', '--parents', '-n', '1', head).split() == [head, SOURCE]
    assert git('rev-parse', SOURCE + '^{tree}').strip() == TREE
    path = repo / NAMESPACE / 'envelope-pins.json'
    pins = read(path)
    assert pins['source_commit'] == SOURCE and pins['source_tree'] == TREE and pins['ref'] == REF
    files = pins['files']
    assert WORKFLOW in files and NAMESPACE + '/envelope/verify_source.py' in files
    expected = set(files) | {NAMESPACE + '/envelope-pins.json'}
    for name, digest in files.items():
        relative(name)
        assert name == WORKFLOW or name.startswith(NAMESPACE + '/')
        target = repo / name
        assert target.is_file() and not target.is_symlink() and target.resolve(strict=True).is_relative_to(repo)
        data = target.read_bytes()
        assert b'\x00' not in data and len(data) <= 2 * 1024 * 1024
        data.decode('utf-8')
        assert sha(target) == digest
    changes = git('diff', '--name-status', '--no-renames', '-z', SOURCE, head).split('\0')[:-1]
    assert changes[::2] == ['A'] * len(expected) and set(changes[1::2]) == expected
    assert not git('status', '--porcelain', '--untracked-files=all')
    return {'status': 'PASS_EXACT_TEXT_OVERLAY', 'source_commit': SOURCE, 'source_tree': TREE,
            'transport_commit': head, 'added_files': len(expected), 'platform': selected}


if __name__ == '__main__':
    import json
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--platform', choices=PINS, required=True)
    args = parser.parse_args()
    print(json.dumps(verify(Path(os.environ['GITHUB_WORKSPACE']).resolve(strict=True), args.platform), sort_keys=True))
