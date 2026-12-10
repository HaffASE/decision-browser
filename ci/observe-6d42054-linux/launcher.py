"""Bind only the owned product/harness ancestry, then exec the unchanged observer."""
import hashlib
import json
import os
from pathlib import Path
import sys


def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def process_identity(pid, proc=Path('/proc')):
    assert type(pid) is int and pid > 1
    directory = proc / str(pid)
    executable = (directory / 'exe').resolve(strict=True)
    fields = dict(line.split(':', 1) for line in (directory / 'status').read_text().splitlines() if ':' in line)
    return executable, int(fields['PPid'].strip()), sha(directory / 'exe')


def bind(config, parent, proc=Path('/proc')):
    product, grandparent, product_sha = process_identity(parent, proc)
    harness, _, harness_sha = process_identity(grandparent, proc)
    assert product == Path(config['product']).resolve(strict=True) and product_sha == config['product_sha256']
    assert harness == Path(config['harness']).resolve(strict=True) and harness_sha == config['harness_sha256']
    return {'product_pid': parent, 'harness_pid': grandparent, 'tag': config['tag'],
            'product_sha256': product_sha, 'harness_sha256': harness_sha,
            'proc_exe_and_ppid_verified': True, 'observer_exec_pid': os.getpid()}


def run(config_path, chrome_args):
    os.umask(0o077)
    config = json.loads(Path(config_path).read_bytes())
    binding = bind(config, os.getppid())
    with Path(config['binding']).open('x') as handle:
        json.dump(binding, handle, indent=2);handle.write('\n')
    assert sha(config['helper']) == config['helper_sha256']
    assert sha(config['observation_source']) == config['observation_sha256']
    args = [sys.executable, '-B', config['helper'], '--real-chrome', config['chrome'],
            '--evidence', config['observation'], '--public-run-tag', config['tag'],
            '--observation-source', config['observation_source'],
            '--expected-observation-sha256', config['observation_sha256'], '--', *chrome_args]
    os.execv(args[0], args)
