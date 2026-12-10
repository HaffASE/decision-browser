"""Offline portable-source checks only. Starts no product, browser or MCP process."""
import ast
import hashlib
import json
import os
from pathlib import Path
import stat
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT / 'harness'))
import binding
import launch
import native_install
import priorities
import verify


class PayloadTests(unittest.TestCase):
    def test_exact_source_files_and_sealed_payload(self):
        pinned = json.loads((ROOT / 'payload-pins.json').read_text())
        self.assertEqual(pinned['source_commit'], binding.SOURCE)
        self.assertEqual(pinned['source_tree'], binding.TREE)
        actual = {str(p.relative_to(ROOT)) for p in ROOT.rglob('*') if p.is_file()
                  and p.name != 'payload-pins.json' and '__pycache__' not in p.parts}
        self.assertEqual(actual, set(pinned['files']))
        for name, item in pinned['files'].items():
            path = ROOT / name
            self.assertFalse(path.is_symlink())
            self.assertEqual(binding.sha(path), item['sha256'])
            self.assertEqual(path.stat().st_size, item['bytes'])
            self.assertEqual(stat.S_IMODE(path.stat().st_mode), item['mode'])
        self.assertEqual(len(binding.verify_sources()['files']), 4)

    def test_all_python_sources_parse_without_execution(self):
        for path in ROOT.rglob('*.py'):
            ast.parse(path.read_text(), filename=str(path))

    def test_fixed_linux_binaries_and_reused_fetch(self):
        self.assertEqual(binding.BINARY_SHA, '6bead67b8636ad274cd43b6a3f8deef4e67c6112449b37741bced9cff9727bdf')
        self.assertEqual(binding.ARCHIVE_SHA, '9814068cc83f7098362b94ee9b5dcfe1bebfccbdabba0ca8c64e01f5cc6c9005')
        self.assertEqual(binding.CODEX_SHA, 'fa832e9d70ff4dd36ae29ac1fa3bfa58f37d4a54e5c0ebfa7b05829bdadf28b0')
        previous = json.loads((ROOT / 'mac-source-handoff.json').read_text())
        self.assertEqual(binding.sha(ROOT / 'fetch_t17.py'), previous['fetch_helper_sha256'])
        self.assertEqual(binding.sha(ROOT / 'frozen-sources.json'), previous['source_frozen_manifest_sha256'])

    def test_seven_original_cases_and_nonrepeating_calendar_selector(self):
        self.assertEqual(launch.CASES, verify.CASES)
        self.assertEqual(set(launch.CASES), set(priorities.SCOPES))
        self.assertEqual(len(launch.CASES), 7)
        choices = {str(i): label for i, label in enumerate(priorities.SCOPES['calendar'])}
        chosen = set()
        self.assertEqual([priorities.match_choice(choices, priorities.PRIORITIES['calendar'], chosen)[1]
                          for _ in range(3)], priorities.SCOPES['calendar'])
        with self.assertRaises(ValueError):
            priorities.match_choice(choices, priorities.PRIORITIES['calendar'], chosen)

    def test_selftest_cannot_become_human_acceptance(self):
        with tempfile.TemporaryDirectory(prefix='human-t16-payload-test-') as temporary:
            directory = Path(temporary)
            (directory / 'invocation.json').write_text(json.dumps({'self_test': True}))
            with self.assertRaisesRegex(AssertionError, 'readiness cannot establish human acceptance'):
                verify.verify_case(directory, 'calendar')

    def test_hotel_repeated_search_is_rejected(self):
        specs = json.loads((ROOT / 'fixture/frozen/fixtures/cases.json').read_text())['cases']
        expected = next(row['expected_events'] for row in specs if row['name'] == 'hotel')
        self.assertTrue(verify.events_match('hotel', {'success': True, 'expected': expected,
            'observed': [expected[1], expected[2], expected[0], expected[3]]}, expected))
        self.assertFalse(verify.events_match('hotel', {'success': True, 'expected': expected,
            'observed': [expected[0], *expected]}, expected))

    def test_clean_environment_never_inherits_credentials_or_personal_registry(self):
        root = ROOT / 'owned-test-case'
        with patch.dict(os.environ, {'PATH': '/usr/bin', 'HOME': '/personal', 'CODEX_HOME': '/personal/codex',
                                     'OPENROUTER_API_KEY': 'unused-test-only', 'GH_TOKEN': 'unused-test-only'}, clear=True):
            env = native_install.env_for(root)
        self.assertEqual(env['HOME'], str(root / 'isolated-home'))
        self.assertEqual(env['CODEX_HOME'], str(root / 'codex-home'))
        self.assertNotIn('GH_TOKEN', env)
        self.assertNotIn('OPENROUTER_API_KEY', env)
        self.assertEqual(set(env), {'PATH', 'HOME', 'CODEX_HOME', 'TMPDIR', 'XDG_CONFIG_HOME',
                                   'XDG_STATE_HOME', 'XDG_CACHE_HOME', 'LANG', 'TERM'})

    def test_future_human_path_uses_absolute_fixed_client_and_loopback_model(self):
        output = ROOT / 'future-case'
        with patch.object(binding, 'codex_binary', return_value=ROOT / 'owned-codex'), \
             patch.object(binding, 'chrome_binary', return_value=str(ROOT / 'owned-chrome')):
            args = launch.codex_command(ROOT / 'owned-product', output, output / 'project', 'http://127.0.0.1:1234')
        self.assertEqual(args[0], str(ROOT / 'owned-codex'))
        joined = '\n'.join(args)
        self.assertIn('http://127.0.0.1:1234/v1', joined)
        self.assertIn('mcp_servers.decision_browser', joined)
        self.assertIn('requires_openai_auth=false', joined)
        self.assertNotIn('https://', joined)
        self.assertNotIn('/Applications/', joined)

    def test_ci_entrypoint_is_selftest_only(self):
        script = (ROOT / 'run.sh').read_text()
        self.assertEqual(script.count('harness/launch.py'), 1)
        self.assertIn('"$evidence/harness/launch.py" --self-test', script)
        self.assertNotIn('app-server', script)
        self.assertNotIn('google-chrome', script)
        self.assertNotIn('workflow_dispatch', script)
        self.assertNotIn('git init', script)
        self.assertNotIn('GH_TOKEN=', script)
        native = (ROOT / 'harness/native_install.py').read_text()
        self.assertIn("'mcp', 'list', '--json'", native)
        self.assertNotIn('Popen', native)

    def test_util_linux_tui_wrapper_is_future_only(self):
        source = (ROOT / 'harness/launch.py').read_text()
        self.assertIn("'--log-out'", source)
        self.assertIn('shlex.join(commands)', source)
        self.assertIn("platform.system() == 'Linux'", source)
        self.assertIn("'install_binding_sha256'", source)
        self.assertIn('native_install.uninstall', source)


if __name__ == '__main__':
    unittest.main(verbosity=2)
