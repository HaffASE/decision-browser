"""Own-project install and read-only native inventory. No MCP server is started."""
import json
import os
from pathlib import Path
import subprocess
import tomllib
import shutil
import stat

import binding


def owned_directory(path, exist_ok=False):
    path.mkdir(mode=0o700, exist_ok=exist_ok)
    assert not path.is_symlink()
    path.chmod(0o700)
    metadata = path.lstat()
    assert stat.S_ISDIR(metadata.st_mode) and metadata.st_uid == os.getuid()
    assert stat.S_IMODE(metadata.st_mode) == 0o700


def env_for(root):
    return {'PATH': os.environ['PATH'], 'HOME': str(root / 'isolated-home'),
            'CODEX_HOME': str(root / 'codex-home'), 'TMPDIR': str(root / 'runtime-tmp'),
            'XDG_CONFIG_HOME': str(root / 'config'), 'XDG_STATE_HOME': str(root / 'state'),
            'XDG_CACHE_HOME': str(root / 'cache'), 'LANG': 'C.UTF-8',
            'TERM': os.environ.get('TERM', 'xterm-256color')}


def run(args, root, label):
    process = subprocess.run([str(x) for x in args], cwd=root / 'project', env=env_for(root),
                             text=True, capture_output=True, timeout=30)
    (root / (label + '.stdout')).write_text(process.stdout)
    (root / (label + '.stderr')).write_text(process.stderr)
    assert process.returncode == 0, f'{label} failed with {process.returncode}'
    return process.stdout


def provision(root, binary, codex):
    assert binding.sha(binary) == binding.BINARY_SHA
    assert binding.sha(codex) == binding.CODEX_SHA
    for name in ('project', 'isolated-home', 'codex-home', 'runtime-tmp', 'config', 'state', 'cache'):
        owned_directory(root / name, exist_ok=True)
    project = root / 'project'
    (root / 'codex-home/config.toml').write_text(
        'cli_auth_credentials_store="ephemeral"\nmcp_oauth_credentials_store="file"\n'
        'model_provider="readiness_offline"\n'
        '[model_providers.readiness_offline]\nname="Owned offline readiness"\n'
        'base_url="http://127.0.0.1:1"\nwire_api="responses"\nrequires_openai_auth=false\n'
        f'[projects.{json.dumps(str(project))}]\ntrust_level="trusted"\n')
    owned_directory(project / '.codex')
    config = project / '.codex/config.toml'
    config.write_text('project_doc_max_bytes=65536\n')
    run([binary, 'install', 'codex', '--project', project, '--admission', 'task_scope', '--json'], root, 'install')
    installed = tomllib.loads(config.read_text())
    assert installed['project_doc_max_bytes'] == 65536
    assert set(installed['mcp_servers']) == {'decision_browser'}
    record = installed['mcp_servers']['decision_browser']
    executable = Path(record['command']).resolve(strict=True)
    assert executable.is_relative_to(root.resolve()) and binding.sha(executable) == binding.BINARY_SHA
    assert record['args'] == ['serve', '--admission', 'task_scope']
    version = run([codex, '--version'], root, 'codex-version').strip()
    assert version == 'codex-cli 0.175.0'
    inventory = json.loads(run([codex, '--no-daemon', '--disable', 'apps', '--disable', 'plugins', '--disable', 'memories',
                               '-C', project, 'mcp', 'list', '--json'], root, 'codex-inventory'))
    assert len(inventory) == 1
    entry = inventory[0]
    assert entry['name'] == 'decision_browser' and entry['enabled'] is True
    assert entry['transport']['type'] == 'stdio'
    assert Path(entry['transport']['command']).resolve() == executable
    assert entry['transport']['args'] == record['args']
    witness = root / 'registered-binary-witness'
    shutil.copyfile(executable, witness)
    proof = {'status': 'ISOLATED_INSTALL_AND_READONLY_INVENTORY_VERIFIED',
             'binary': str(executable), 'binary_sha256': binding.BINARY_SHA,
             'codex_binary': str(codex), 'codex_binary_sha256': binding.CODEX_SHA,
             'client_version': version, 'registration': record,
             'registration_file': str(config), 'registration_sha256': binding.sha(config),
             'binary_witness': str(witness), 'binary_witness_sha256': binding.sha(witness),
             'inventory': inventory, 'config_home': str(root / 'codex-home'),
             'project': str(project), 'mcp_server_starts': 0, 'task_starts': 0,
             'form_responses_sent': 0, 'model_calls': 0}
    (root / 'installed-config.toml').write_bytes(config.read_bytes())
    (root / 'install-binding.json').write_text(json.dumps(proof, indent=2) + '\n')
    return proof


def uninstall(root, binary):
    run([binary, 'uninstall', 'codex', '--project', root / 'project', '--json'], root, 'uninstall')
    config = root / 'project/.codex/config.toml'
    remaining = tomllib.loads(config.read_text())
    assert remaining['project_doc_max_bytes'] == 65536
    assert 'decision_browser' not in remaining.get('mcp_servers', {})
    (root / 'uninstalled-config.toml').write_bytes(config.read_bytes())
