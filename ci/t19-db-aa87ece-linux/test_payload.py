"""Offline checks only: no browser, provider, download, subprocess runtime or Git."""
import ast
from contextlib import redirect_stdout
import copy
import io
import json
from pathlib import Path
import re
import shutil
import tempfile
import unittest
from unittest.mock import patch
import urllib.error

import fetch_t17
import prepare_chrome
import run_native
import seal_evidence
import validate

HERE=Path(__file__).resolve().parent


def source_function(name):
    tree=ast.parse((HERE/'probe.py').read_text())
    node=next(n for n in tree.body if isinstance(n,ast.FunctionDef) and n.name==name)
    namespace={'MODEL':'t19-owned-ready'}
    exec(compile(ast.Module(body=[node],type_ignores=[]),'owned-test','exec'),namespace)
    return namespace[name]


class Tests(unittest.TestCase):
    def test_exact_payload(self):
        validate.handoff(HERE)
        self.assertEqual(validate.sha((HERE/'fixture.html').read_bytes()),validate.FIXTURE_SHA)

    def test_changed_extra_and_symlink_payload_fail(self):
        for kind in ('changed','extra','symlink'):
            with tempfile.TemporaryDirectory() as temp:
                root=Path(temp).resolve();copied=root/'payload';shutil.copytree(HERE,copied)
                target=copied/'probe.py'
                if kind=='changed': target.write_text(target.read_text()+'# changed\n')
                elif kind=='extra': (copied/'extra').write_text('extra')
                else:
                    target.rename(root/'probe.py');target.symlink_to(root/'probe.py')
                with self.assertRaises(AssertionError): validate.handoff(copied)

    def test_public_payload_has_no_workstation_paths(self):
        for path in HERE.iterdir():
            self.assertTrue(path.is_file())
            self.assertIsNone(re.search(rb'/(?:Users|home)/[A-Za-z0-9._-]+/',path.read_bytes()),path.name)

    def test_observer_lock_is_exact_pinned_subset(self):
        data=(HERE/'requirements-observer.txt').read_bytes()
        receipt=json.loads((HERE/'requirements-source.json').read_bytes())
        self.assertEqual(validate.sha(data),receipt['subset_sha256'])
        lines=data.decode().splitlines();self.assertEqual(lines[0],'websockets==15.0.1 \\')
        self.assertTrue(all(re.fullmatch(r'    --hash=sha256:[a-f0-9]{64}(?: \\)?',line) for line in lines[1:] if line))
        self.assertEqual(receipt['normalized_source_sha256'],'9dbfe69596f35e8a65cb241cdbcf295c22b684964ce572f68b4280da28f78835')

    def test_downloader_retains_exact_t17_product_only(self):
        self.assertEqual(fetch_t17.RUN_ID,48551865811);self.assertEqual(fetch_t17.ARTIFACT_ID,16408782587)
        self.assertEqual(fetch_t17.ZIP_SHA,'421c71a748031c1ac0c04cce2dc8f67ae119da82307679f3b4d9eb06c7e3fef9')
        self.assertEqual(fetch_t17.SPECS,{validate.PACKAGE:(2931051,validate.ARCHIVE_SHA)})

    def test_redirect_rejects_unapproved_destinations(self):
        for url in ('http://productionresults1.blob.core.windows.net/a','https://example.invalid/a',
                    'https://user@productionresults1.blob.core.windows.net/a','https://productionresults1.blob.core.windows.net:444/a'):
            with self.assertRaises(AssertionError): fetch_t17.validate_redirect(url)
        self.assertEqual(fetch_t17.validate_redirect('https://productionresults1.blob.core.windows.net/a'),
                         'https://productionresults1.blob.core.windows.net/a')

    def test_redirect_request_has_no_authorization(self):
        class Response:
            def __enter__(self): return self
            def __exit__(self,*args): pass
            def read(self,_): return b''
        class Opener:
            def __init__(self): self.requests=[]
            def open(self,request,timeout):
                self.requests.append(request)
                if len(self.requests)==1:
                    raise urllib.error.HTTPError(request.full_url,302,'redirect',{'Location':'https://productionresults1.blob.core.windows.net/a'},None)
                return Response()
        with tempfile.TemporaryDirectory() as temp:
            opener=Opener()
            with self.assertRaises(AssertionError): fetch_t17.download('owned-dummy-token',Path(temp)/'archive',opener)
            self.assertEqual(opener.requests[0].get_header('Authorization'),'Bearer owned-dummy-token')
            self.assertIsNone(opener.requests[1].get_header('Authorization'))

    def test_bad_package_is_rejected_before_extract(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp);archive=root/'bad.tar.gz';archive.write_bytes(b'wrong')
            with self.assertRaises(AssertionError): run_native.extract_package(archive,root)

    def test_chrome_archive_path_escape_rejected(self):
        for name in ('/chrome-linux64/bad','chrome-linux64/../bad','wrong/bad','chrome-linux64/./bad'):
            with self.assertRaises(AssertionError): prepare_chrome.member_path(name)

    def test_dummy_selects_only_offered_done(self):
        response=source_function('ready_response')({'model':'t19-owned-ready','questions':{
            'operation':{'type':'choice','criteria':{'DONE':'Done','CLICK':'Click'}},
            'confidence':{'type':'noul'}}})
        self.assertEqual(response['answers']['operation']['choice'],'DONE')
        with self.assertRaises(AssertionError): source_function('ready_response')({'model':'t19-owned-ready','questions':{
            'operation':{'type':'choice','criteria':{'CLICK':'Click'}}}})

    def test_single_start_and_no_consent_or_security_flags(self):
        source=(HERE/'probe.py').read_text();self.assertEqual(source.count("mcp.tool('start_task'"),1)
        self.assertNotIn('present_admission',source);self.assertNotIn('accept_admission',source)
        self.assertNotIn('--no-sandbox',source);self.assertNotIn('--ignore-certificate-errors',source)
        self.assertIn("cdp(socket,'Runtime.evaluate'",source)
        self.assertNotIn('Page.navigate',source);self.assertNotIn('Emulation.',source)
        self.assertIn('owned_descendants(parent)',source)

    def test_host_and_runtime_environment_is_scoped(self):
        source=(HERE/'run_native.py').read_text()
        self.assertIn("env['RUNNER_ENVIRONMENT']=='github-hosted'",source)
        self.assertIn("env['GITHUB_RUN_ATTEMPT']=='1'",source)
        self.assertIn("not env.get('GH_TOKEN') and not env.get('GITHUB_TOKEN')",source)
        self.assertIn("'--require-hashes','--only-binary=:all:'",source)
        self.assertIn("'--index-url','https://pypi.org/simple'",source)
        self.assertNotIn('--trusted-host',source);self.assertNotIn('dict(os.environ)',source)
        self.assertIn("'install','codex','--project',project",source)
        self.assertIn("'uninstall','codex','--project',project",source)

    def test_early_marker_and_failure_seal(self):
        with tempfile.TemporaryDirectory() as temp,redirect_stdout(io.StringIO()):
            root=seal_evidence.initialize(Path(temp).resolve())
            self.assertEqual(root.name,'t19-db-linux-evidence')
            self.assertEqual(seal_evidence.seal(Path(temp),0),1)
            status=json.loads((root/'evidence-status.json').read_bytes())
            self.assertEqual(status['status'],'INCOMPLETE_ORIGINAL_NATIVE_DB_PROOF')
            self.assertTrue((root/'SHA256SUMS').is_file())
            with self.assertRaises(FileExistsError): seal_evidence.initialize(Path(temp))

    def test_upload_symlink_rejected(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp).resolve();(root/'target').mkdir();(root/validate.EVIDENCE_NAME).symlink_to(root/'target')
            with self.assertRaises(AssertionError): seal_evidence.evidence_path(root)

    def synthetic(self,root):
        artifact=b'{"checks_passed":1}'
        (root/'artifact.bin').write_bytes(artifact);(root/'fixture.html').write_bytes((HERE/'fixture.html').read_bytes())
        files={
            'native-host.json':{'system':'Linux','machine':'x86_64','ubuntu':'22.04','uid':1001,'github_job':validate.JOB,
                'github_run_attempt':1,'source_commit':validate.SOURCE,'source_tree':validate.TREE},
            'chrome-input.json':{'download':{'sha256':validate.CHROME_ARCHIVE_SHA},'extracted':{'binary_sha256':validate.CHROME_BINARY_SHA},
                'sandbox_disabled':False,'sha256_pins_checked_before_execution':True},
            'installed.json':{'archive_sha256':validate.ARCHIVE_SHA,'installed_sha256':validate.BINARY_SHA,
                'registered_args':['serve','--admission','task_scope'],'launched_registered_command':True,'unrelated_setting_preserved':True},
            'native-result.json':{'status':'PASS_ONE_NATIVE_INSTALLED_DB_READ_ONLY_TASK','native_attempts':1,'original_error':None,
                'start_task_calls':1,'request':{'mode':'isolated','goal':validate.GOAL,'limits':validate.LIMITS,'start_url':'http://127.0.0.1:1/toy/',
                'checks':[{'kind':'text','target':'#status','expected':'Ready'}]},'capabilities':{'provider':'local','provider_ready':True,'admission_mode':'task_scope'},
                'run_id':'owned-run','snapshot':{'result':{'run_id':'owned-run','terminal':'verified','functional':'verified','usage':{'steps':0,'calls':0,'input_bytes':0},'artifact_ids':['a']},'pending_proposal':None},
                'forms':0,'external_provider_calls':0,'paid_calls':0,'scored_t19_trials':0,'fixture_gets':[{'path':'/toy/'}],
                'fixture_effect_posts':[],'provider_errors':[],'artifact':{'sha256':validate.sha(artifact),'chunk_sha256':validate.sha(artifact),'eof':True,'total_bytes':len(artifact)}},
            'browser-observation.json':{'processes':[{'executable_sha256':validate.CHROME_BINARY_SHA,'arguments':['--headless=new']}],
                'cdp_version':{'Browser':'Chrome/160.0.8195.19'},'renderer':{'url':'http://127.0.0.1:1/toy/','status':'Ready','viewport':{'width':900,'height':613},'locale':'en-US','timezone':'UTC','dpr':1},'renderer_limit':None},
            'runtime-cleanup.json':{'runtime_removed':True,'remaining_owned_processes':[],'profiles_remaining':[],'registration_uninstalled':True}}
        for name,value in files.items(): (root/name).write_text(json.dumps(value))
        return files

    def test_full_native_validator_shape(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp);self.synthetic(root)
            self.assertEqual(validate.validate(root)['status'],'PASS_NATIVE_LINUX_INSTALLED_DB_CFT160_READY')

    def test_renderer_unavailable_is_explicitly_limited(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp);files=self.synthetic(root)
            files['browser-observation.json'].update(renderer=None,renderer_limit='closed before renderer observation')
            (root/'browser-observation.json').write_text(json.dumps(files['browser-observation.json']))
            self.assertIsNone(validate.validate(root)['observed_renderer'])

    def test_missing_native_evidence_and_extra_effects_fail(self):
        for name,field,value in [('native-result.json','fixture_gets',[]),('native-result.json','fixture_effect_posts',[{'path':'/effect'}]),
            ('native-result.json','start_task_calls',2),('native-result.json','forms',1),('browser-observation.json','processes',[]),
            ('browser-observation.json','cdp_version',None),('runtime-cleanup.json','registration_uninstalled',False)]:
            with self.subTest(field=field),tempfile.TemporaryDirectory() as temp:
                root=Path(temp);files=self.synthetic(root);files[name][field]=value;(root/name).write_text(json.dumps(files[name]))
                with self.assertRaises(AssertionError): validate.validate(root)

    def test_artifact_corruption_rejected(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp);self.synthetic(root);(root/'artifact.bin').write_text('{}')
            with self.assertRaises(AssertionError): validate.validate(root)


if __name__=='__main__': unittest.main()
