"""Public input pins and fail-closed validation of one native installed DB task."""
import argparse
import hashlib
import json
from pathlib import Path

SOURCE = 'aa87ece2878ded0b08362456d49e79d7a4ffd799'
TREE = '7b18e392343d29fada3923189b6623b280e08cb1'
REF = 'refs/heads/codex/t19-db-aa87ece-linux-keyless-20261210'
JOB = 't19-db-linux-amd64'
EVIDENCE_NAME = 't19-db-linux-evidence'
PACKAGE = 'decision-browser-0.4.0-x86_64-unknown-linux-gnu.tar.gz'
BUNDLE = 'decision-browser-0.4.0-x86_64-unknown-linux-gnu'
ARCHIVE_SHA = '9814068cc83f7098362b94ee9b5dcfe1bebfccbdabba0ca8c64e01f5cc6c9005'
BINARY_SHA = '6bead67b8636ad274cd43b6a3f8deef4e67c6112449b37741bced9cff9727bdf'
CHROME_ARCHIVE_SHA = 'ba295919382ff9695960754ef033405f1143183b7e2801aeafa73371850e7e88'
CHROME_BINARY_SHA = 'eee6647fcd39aee31cbc3e343fc9bf36193baf72d7d984bd6cbf4d131711fcf9'
FIXTURE_SHA = 'eb60867572128d102007bd7cd49b0ac0398d98402ee51b7d6894afdb34501d97'
LIMITS = {'max_steps':24,'max_provider_calls':12,'max_seconds':75,'max_input_bytes':131072}
GOAL = 'Read the Ready status on the owned Jev readiness fixture. The status is already Ready.'


def sha(data):
    return hashlib.sha256(data).hexdigest()


def read(path):
    return json.loads(path.read_bytes())


def handoff(payload):
    pins = read(payload / 'payload-pins.json')
    assert pins['source_commit'] == SOURCE and pins['source_tree'] == TREE
    assert {p.name for p in payload.iterdir()} == set(pins['files']) | {'payload-pins.json'}
    for name, expected in pins['files'].items():
        path = payload / name
        assert path.is_file() and not path.is_symlink() and sha(path.read_bytes()) == expected, name
    assert sha((payload / 'fixture.html').read_bytes()) == FIXTURE_SHA
    return pins


def validate(root):
    host = read(root / 'native-host.json')
    assert host['system'] == 'Linux' and host['machine'] == 'x86_64' and host['ubuntu'] == '22.04'
    assert host['uid'] != 0 and host['github_job'] == JOB and host['github_run_attempt'] == 1
    assert host['source_commit'] == SOURCE and host['source_tree'] == TREE
    chrome = read(root / 'chrome-input.json')
    assert chrome['download']['sha256'] == CHROME_ARCHIVE_SHA
    assert chrome['extracted']['binary_sha256'] == CHROME_BINARY_SHA
    assert chrome['sandbox_disabled'] is False and chrome['sha256_pins_checked_before_execution'] is True
    installed = read(root / 'installed.json')
    assert installed['archive_sha256'] == ARCHIVE_SHA and installed['installed_sha256'] == BINARY_SHA
    assert installed['registered_args'] == ['serve','--admission','task_scope']
    assert installed['launched_registered_command'] is True and installed['unrelated_setting_preserved'] is True
    result = read(root / 'native-result.json')
    assert result['status'] == 'PASS_ONE_NATIVE_INSTALLED_DB_READ_ONLY_TASK' and result['native_attempts'] == 1
    assert result['original_error'] is None and result['start_task_calls'] == 1
    assert result['request']['mode'] == 'isolated' and result['request']['goal'] == GOAL
    assert result['request']['limits'] == LIMITS
    assert result['request']['checks'] == [{'kind':'text','target':'#status','expected':'Ready'}]
    assert result['capabilities']['provider'] == 'local' and result['capabilities']['provider_ready'] is True
    assert result['capabilities']['admission_mode'] == 'task_scope'
    final = result['snapshot']['result']
    assert final['run_id'] == result['run_id'] and final['terminal'] == final['functional'] == 'verified'
    assert result['snapshot']['pending_proposal'] is None and final['usage']['steps'] == 0
    assert final['usage']['calls'] <= 12 and final['usage']['input_bytes'] <= 131072
    assert result['forms'] == 0 and result['external_provider_calls'] == result['paid_calls'] == result['scored_t19_trials'] == 0
    assert result['fixture_gets'] and any(r['path'] == '/toy/' for r in result['fixture_gets'])
    assert all(r['path'] in ('/toy/','/favicon.ico') for r in result['fixture_gets'])
    assert result['fixture_effect_posts'] == result['provider_errors'] == []
    assert sha((root / 'fixture.html').read_bytes()) == FIXTURE_SHA
    raw = (root / 'artifact.bin').read_bytes()
    assert json.loads(raw) == {'checks_passed':1}
    assert result['artifact']['sha256'] == result['artifact']['chunk_sha256'] == sha(raw)
    assert result['artifact']['eof'] and result['artifact']['total_bytes'] == len(raw)
    assert len(final['artifact_ids']) == 1
    browser = read(root / 'browser-observation.json')
    assert browser['processes'] and all(row['executable_sha256'] == CHROME_BINARY_SHA for row in browser['processes'])
    assert all('--no-sandbox' not in row['arguments'] and '--disable-setuid-sandbox' not in row['arguments'] for row in browser['processes'])
    assert browser['cdp_version'] is not None, 'actual_browser_cdp_version_unobserved'
    assert browser['cdp_version']['Browser'] == 'Chrome/160.0.8195.19'
    if browser['renderer'] is not None:
        renderer=browser['renderer']
        assert renderer['url'] == result['request']['start_url'] and renderer['status'] == 'Ready'
        assert renderer['viewport']['width'] > 0 and renderer['viewport']['height'] > 0 and renderer['dpr'] > 0
        assert isinstance(renderer['locale'],str) and renderer['locale'] and isinstance(renderer['timezone'],str) and renderer['timezone']
    else:
        assert browser['renderer_limit']
    cleanup = read(root / 'runtime-cleanup.json')
    assert cleanup['runtime_removed'] and cleanup['remaining_owned_processes'] == []
    assert cleanup['profiles_remaining'] == [] and cleanup['registration_uninstalled'] is True
    return {'status':'PASS_NATIVE_LINUX_INSTALLED_DB_CFT160_READY', 'source_commit':SOURCE,'source_tree':TREE,
            'run_id':result['run_id'],'actual_paired_trials':0,'paid_calls':0,'fixture_sha256':FIXTURE_SHA,
            'observed_cdp_version':browser['cdp_version'],'observed_renderer':browser['renderer'],
            'renderer_limit':browser['renderer_limit']}


def main():
    parser=argparse.ArgumentParser();parser.add_argument('--payload',type=Path,required=True)
    parser.add_argument('--evidence',type=Path);args=parser.parse_args()
    handoff(args.payload)
    if args.evidence: print(json.dumps(validate(args.evidence),indent=2))


if __name__ == '__main__':
    main()
