"""Offline checks only: no browser, executable, model, provider or network launch."""
import contextlib
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import runpy
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
import zipfile

import fetch_t17 as FETCH
import seal_evidence as SEAL
import validate_inputs as INPUT

HERE = Path(__file__).resolve().parent


def elf(architecture=b"\x3e\x00"):
    content=bytearray(64)
    content[:6]=b"\x7fELF\x02\x01"
    content[18:20]=architecture
    return bytes(content)


class FrozenTests(unittest.TestCase):
    def test_exact_mac_harness_and_fixture_sources_bound(self):
        pins=INPUT.verify_payload()
        self.assertEqual(pins['fixture_sha256'],'c254aeb696595f5d7f85370c09caa469d4e04f8df94f70f4ef35fd504476584a')
        self.assertEqual(pins['mac_harness_files']['seven-probe.py'],'917138a9064d61cc74f6ba9fff6d88d7c60e4580f7093c80e3827efad3b541a6')

    def test_changed_fixture_and_priorities_reject(self):
        for name in ('priorities.py','frozen/fixtures/cases.json'):
            with self.subTest(name=name),tempfile.TemporaryDirectory() as temp:
                root=Path(temp)/'payload';shutil.copytree(HERE,root)
                (root/name).write_bytes(b'changed')
                with self.assertRaises(AssertionError):INPUT.verify_payload(root)

    def test_native_elf_64_x86_required(self):
        with tempfile.TemporaryDirectory() as temp:
            binary=Path(temp)/'fixture'
            binary.write_bytes(elf())
            self.assertEqual(INPUT.elf_header(binary),elf().hex())
            for data in (b'MZ',elf(b'\xb7\x00')):
                binary.write_bytes(data)
                with self.assertRaises(AssertionError):INPUT.elf_header(binary)

    def test_installed_adapter_preserves_native_relay_and_private_paths(self):
        source=(HERE/'app-server-installed-probe.py').read_text()
        self.assertIn('T16_APPSERVER_CONFIG_OVERRIDE',source)
        self.assertIn('child_env = {key: value for key, value in env.items() if key != "T16_APPSERVER_CONFIG_OVERRIDE"}',source)
        self.assertIn('SCRATCH = Path(os.environ["T16_SEVEN_SCRATCH"]).resolve()',source)
        self.assertIn('prefix="i-"',source)
        self.assertIn(INPUT.CODEX_SHA,source)
        maximum='/tmp/d7.XXXXXX/i-xxxxxxxx/t/.org.chromium.Chromium.xxxxxx/SingletonSocket'
        self.assertLess(len(os.fsencode(maximum)),108)

    def test_app_server_disables_plugins_in_the_original_global_cli_position(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary)
            with patch.dict(os.environ,{'GITHUB_WORKSPACE':str(root),'T16_SEVEN_SCRATCH':str(root)}):
                classes=runpy.run_path(str(HERE/'app-server-installed-probe.py'))
            with patch('subprocess.Popen') as launch,patch('threading.Thread'):
                server=classes['AppServer']('fixture-codex',root,{'PATH':'/usr/bin'})
                self.assertEqual(launch.call_args.args[0],
                    ['fixture-codex','--disable','plugins','app-server','--listen','stdio://'])
                self.assertEqual(launch.call_args.kwargs['env'],{'PATH':'/usr/bin'})
                server.stderr.close()

    def test_job_checks_the_pinned_binary_feature_with_an_isolated_config(self):
        runner=(HERE/'run.sh').read_text()
        self.assertIn("arguments=[str(codex),'--disable','plugins','features','list']",runner)
        self.assertIn("rows==[['plugins','stable','false']]",runner)
        self.assertIn("isolated_config_root_removed",runner)
        self.assertIn("TemporaryDirectory(prefix='codex-feature-'",runner)


class FetchTests(unittest.TestCase):
    def archives(self, folder, extra=None):
        result = {}
        for kind, name, content in (('t17', 'inputs/product.tar.gz', b'product'),
                                    ('readiness', 'harness/fixture-helper', elf())):
            path = folder / (kind + '.zip')
            with zipfile.ZipFile(path, 'w') as archive:
                archive.writestr(name, content)
                if extra and kind == 't17':
                    item = zipfile.ZipInfo(extra[0]); item.external_attr = extra[1] << 16
                    archive.writestr(item, b'bad')
            result[kind] = path
        return result

    def specs(self):
        return {'product.tar.gz': ('t17', 'inputs/product.tar.gz', 7, hashlib.sha256(b'product').hexdigest()),
                'fixture-helper': ('readiness', 'harness/fixture-helper', 64, hashlib.sha256(elf()).hexdigest())}

    def pins(self, archives):
        return {kind: dict(FETCH.INPUTS[kind], zip_sha256=FETCH.sha(path)) for kind, path in archives.items()}

    def test_exact_selected_members_only_and_native_executable_mode(self):
        with tempfile.TemporaryDirectory() as temp:
            folder=Path(temp); archives=self.archives(folder)
            with patch.object(FETCH,'SPECS',self.specs()), patch.object(FETCH,'INPUTS',self.pins(archives)), patch.object(INPUT,'verify_provenance',return_value={'status':'OFFLINE_FIXTURE'}):
                receipt=FETCH.extract_inputs(archives,folder/'input')
            self.assertEqual(set(p.name for p in (folder/'input').iterdir()), {'product.tar.gz','fixture-helper','t17-inputs.json'})
            self.assertEqual(stat.S_IMODE((folder/'input/fixture-helper').stat().st_mode),0o700)
            self.assertEqual(receipt['github_run_id'],48656446694)
            self.assertEqual(receipt['artifact_id'],16460998340)
            self.assertEqual(receipt['helper_provenance']['artifact_id'],16466280483)

    def test_path_traversal_and_symlink_members_reject_before_output(self):
        for extra in (('../escape',stat.S_IFREG|0o644),('harness/alias',stat.S_IFLNK|0o777)):
            with self.subTest(extra=extra), tempfile.TemporaryDirectory() as temp:
                folder=Path(temp); archives=self.archives(folder,extra)
                with patch.object(FETCH,'INPUTS',self.pins(archives)), self.assertRaises(AssertionError):
                    FETCH.extract_inputs(archives,folder/'input')
                self.assertFalse((folder/'input').exists())

    def test_wrong_original_archive_digest_rejects(self):
        with tempfile.TemporaryDirectory() as temp:
            folder=Path(temp); archives=self.archives(folder)
            with self.assertRaises(AssertionError):
                FETCH.extract_inputs(archives,folder/'input')
            self.assertFalse((folder/'input').exists())

    def test_redirect_allowlist_and_no_authorization_forwarding(self):
        FETCH.validate_redirect('https://productionresultssa1.blob.core.windows.net/path?sig=offline')
        for url in ('http://productionresultssa1.blob.core.windows.net/path','https://outside.invalid/path',
                    'https://user@productionresultssa1.blob.core.windows.net/path'):
            with self.subTest(url=url), self.assertRaises(AssertionError):
                FETCH.validate_redirect(url)
        self.assertIsNone(FETCH.NoRedirect().redirect_request(None,None,None,None,None,None))


class PackagingTests(unittest.TestCase):
    def test_fixed_early_marker_same_run_and_no_native_replay(self):
        with tempfile.TemporaryDirectory() as temp,contextlib.redirect_stdout(io.StringIO()):
            workspace=Path(temp);root=SEAL.initialize(workspace)
            self.assertEqual(root,workspace.resolve()/'t16-task-scope-evidence')
            self.assertTrue((root/'run-started.json').is_file())
            SEAL.start_run(workspace)
            with self.assertRaises(FileExistsError):SEAL.start_run(workspace)

    def test_missing_proof_never_green_and_status_inventory_retained(self):
        with tempfile.TemporaryDirectory() as temp,contextlib.redirect_stdout(io.StringIO()):
            workspace=Path(temp);root=SEAL.initialize(workspace)
            self.assertEqual(SEAL.seal(workspace,0),1)
            status=json.loads((root/'evidence-status.json').read_text())
            self.assertEqual(status['status'],'INCOMPLETE_NATIVE_TASK_SCOPE_SEVEN')
            self.assertEqual(status['human_T16'],'PENDING')
            self.assertEqual(status['evidence_file_count'],len(list(root.iterdir())))
            for line in (root/'SHA256SUMS').read_text().splitlines():
                digest,name=line.split('  ',1)
                self.assertEqual(digest,hashlib.sha256((root/name).read_bytes()).hexdigest())

    def test_real_runner_early_guard_failure_preserves_original_no_download(self):
        with tempfile.TemporaryDirectory() as temp:
            workspace=Path(temp);driver=workspace/'ci/t16-task-scope-818cff5-linux'
            shutil.copytree(HERE,driver)
            tools=workspace/'tools';tools.mkdir();(tools/'python').symlink_to(sys.executable)
            event=workspace/'event.json';event.write_text('{}')
            env={'PATH':str(tools)+os.pathsep+os.environ['PATH'],'GITHUB_WORKSPACE':str(workspace),
                 'RUNNER_TEMP':str(workspace),'GITHUB_EVENT_PATH':str(event),'GITHUB_REPOSITORY':'offline-reject'}
            result=subprocess.run(['bash',str(driver/'run.sh')],cwd=workspace,env=env,capture_output=True,text=True,timeout=15)
            root=workspace/'t16-task-scope-evidence'
            self.assertNotEqual(result.returncode,0)
            self.assertIn('AssertionError',(root/'runner.stderr').read_text())
            self.assertIn('T16_TASK_SCOPE_FINAL',result.stdout)
            self.assertFalse((root/'codex-input.json').exists())
            self.assertFalse((root/'first-attempts').exists())


class FormBindingTests(unittest.TestCase):
    def auditor(self):
        with patch.dict(os.environ,{'T16_SEVEN_EVIDENCE':'/private/tmp/offline-not-created/first-attempts'}):
            spec=importlib.util.spec_from_file_location('offline_audit',HERE/'audit-seven.py')
            module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module)
        return module

    def test_only_exact_fresh_loopback_beta_binding_is_eligible(self):
        audit=self.auditor()
        request={'start_url':'http://127.0.0.1:12345/calendar'}
        proposal={'run_id':'fixture-run','kind':'beta','operation':'click','classification':'unresolved',
                  'action_confirmation_eligible':True,'url':request['start_url'],'destination_url':request['start_url'],
                  'document_origin':'http://127.0.0.1:12345','destination_origin':'http://127.0.0.1:12345',
                  'digest':'a'*64,'expires_at':20}
        audit.validate_fixture_form(proposal,request,'fixture-run',10)
        for key,value in (('run_id','different'),('kind','other'),('operation','type'),('digest','unknown'),
                          ('destination_url','https://outside.invalid/'),('destination_origin','http://127.0.0.1:54321'),
                          ('expires_at',5),('action_confirmation_eligible',False)):
            with self.subTest(key=key),self.assertRaises(AssertionError):
                audit.validate_fixture_form(dict(proposal,**{key:value}),request,'fixture-run',10)


if __name__=='__main__':
    unittest.main(verbosity=2)
