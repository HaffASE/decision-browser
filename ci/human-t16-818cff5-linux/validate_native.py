"""Native readiness evidence validation. Never awards human T16 acceptance."""
import json
from pathlib import Path
import platform
import subprocess
import sys
import tomllib

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT / 'harness'))
import binding


def read(path):
    return json.loads(path.read_text())


def main():
    assert platform.system() == 'Linux' and platform.machine() == 'x86_64'
    binding.verify_binding()
    host = binding.runtime()['host']
    assert host == {'system': 'Linux', 'machine': 'x86_64', 'os_id': 'ubuntu', 'os_version_id': '22.04'}
    codex_input = read(ROOT / 'codex-input.json')
    assert codex_input['release'] == 'openai/codex@rust-v0.175.0'
    assert codex_input['archive_sha256'] == binding.CODEX_ARCHIVE_SHA
    assert codex_input['archive_bytes'] == binding.CODEX_ARCHIVE_BYTES
    assert codex_input['binary_sha256'] == binding.CODEX_SHA
    install = read(ROOT / 'install-readiness.json')
    assert install['status'] == 'ISOLATED_INSTALL_AND_READONLY_INVENTORY_VERIFIED'
    assert install['binary_sha256'] == binding.BINARY_SHA
    assert install['codex_binary_sha256'] == binding.CODEX_SHA
    assert install['client_version'] == 'codex-cli 0.175.0'
    assert install['private_registration_uninstalled'] is True
    base = ROOT / 'isolated-registration'
    assert binding.sha(base / 'registered-binary-witness') == install['binary_witness_sha256'] == binding.BINARY_SHA
    assert binding.sha(base / 'installed-config.toml') == install['registration_sha256']
    registered = tomllib.loads((base / 'installed-config.toml').read_text())
    assert registered['mcp_servers']['decision_browser'] == install['registration']
    assert install['registration']['args'] == ['serve', '--admission', 'task_scope']
    assert Path(install['registration']['command']).is_relative_to(base)
    remaining = tomllib.loads((base / 'uninstalled-config.toml').read_text())
    assert remaining['project_doc_max_bytes'] == 65536
    assert 'decision_browser' not in remaining.get('mcp_servers', {})
    assert install['inventory'] == read(base / 'codex-inventory.stdout')
    assert len(install['inventory']) == 1
    assert install['inventory'][0]['name'] == 'decision_browser'
    assert install['inventory'][0]['transport']['command'] == install['registration']['command']
    assert all(install[name] == 0 for name in ('mcp_server_starts', 'task_starts', 'form_responses_sent', 'model_calls'))
    summary = read(ROOT / 'self-test/summary.json')
    assert summary['status'] == 'READINESS_ONLY' and summary['human_T16'] == 'PENDING'
    cases = ('calendar', 'hotel', 'autocomplete', 'consent', 'delayed_menu', 'below_fold', 'article')
    assert [row['case'] for row in summary['cases']] == list(cases)
    assert all(row['success'] and row['self_test'] and row['target_effects'] == 0
               and row['codex_started'] is False and row['mcp_started'] is False
               and row['native_human'] is False for row in summary['cases'])
    for case in cases:
        directory = ROOT / 'self-test' / case
        assert read(directory / 'oracle.json')['observed'] == []
        assert not (directory / 'mcp-stdio.jsonl').exists()
        assert not (directory / 'terminal.txt').exists()
        invocation = read(directory / 'invocation.json')
        assert invocation['native_runtime_inputs_sha256'] == binding.sha(ROOT / 'runtime-inputs.json')
        assert invocation['sources'] == {p.name: binding.sha(p) for p in (ROOT / 'harness').glob('*.py')}
    rejection = subprocess.run([sys.executable, '-B', ROOT / 'harness/verify.py', ROOT / 'self-test'],
                               capture_output=True, text=True, timeout=20)
    assert rejection.returncode != 0 and 'readiness cannot establish human acceptance' in rejection.stderr
    (ROOT / 'human-verifier-selftest-rejection.log').write_text(rejection.stdout + rejection.stderr)
    t17 = read(ROOT / 't17-inputs.json')
    assert t17['source_commit'] == binding.SOURCE and t17['source_tree'] == binding.TREE
    assert t17['github_run_id'] == 48656446694 and t17['artifact_id'] == 16460998340
    assert t17['selected_archives'][binding.ARCHIVE.name]['sha256'] == binding.ARCHIVE_SHA
    result = {'status': 'PASS_NATIVE_LINUX_HUMAN_READINESS_ONLY', 'human_T16': 'PENDING',
              'host': host,
              'source_commit': binding.SOURCE, 'source_tree': binding.TREE,
              'product_archive_sha256': binding.ARCHIVE_SHA, 'product_binary_sha256': binding.BINARY_SHA,
              'codex_binary_sha256': binding.CODEX_SHA, 'fixture_binary_sha256': binding.FIXTURE_SHA,
              'isolated_install_and_client_inventory_verified': True,
              'private_registration_uninstalled': True, 'seven_loopback_selftests_passed': True,
              'human_verifier_rejects_selftest': True, 'human_confirmations': 0, 'form_responses_sent': 0,
              'tui_starts': 0, 'mcp_server_starts': 0, 'mcp_task_starts': 0, 'chrome_starts': 0,
              'external_provider_calls': 0, 'local_selector_http_calls': 7, 'fixture_effects': 0,
              'retained_proof_sha256': {name: binding.sha(ROOT / name) for name in (
                  'runtime-inputs.json', 'install-readiness.json', 'self-test/summary.json',
                  'codex-input.json', 't17-inputs.json', 'harness-build.log', 'payload-pins.json')},
              'limits': ['Native interactive TUI/forms remain pending until explicit user readiness.',
                         'Read-only inventory validates registration visibility and starts no MCP server.']}
    (ROOT / 'verified-native.json').write_text(json.dumps(result, indent=2) + '\n')
    print(json.dumps(result, indent=2))


if __name__ == '__main__':
    main()
