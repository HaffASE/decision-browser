"""Offline-only launcher/evidence checks. No native processes or HTTP listeners."""
import ast
import copy
from html.parser import HTMLParser
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import comparison
from fixture import OwnedFixture
from jev_support import PLATFORMS,REF,chrome_arguments
import native_probe
import run_native
import verify_native


class Text(HTMLParser):
    def __init__(self):super().__init__();self.text=[];self.tags=[]
    def handle_data(self,value):self.text.append(value)
    def handle_starttag(self,tag,attrs):self.tags.append((tag,dict(attrs)))


class LauncherTests(unittest.TestCase):
    def complete(self,fixture,page):
        row,status,body=fixture.reserve_document(page);row['completed']=True
        return status,body

    def test_below_pair_has_identical_neutral_documents_and_three_effects(self):
        first=OwnedFixture('stock_below',Path('.'));second=OwnedFixture('metered_below',Path('.'))
        for page in range(3):
            status,body=self.complete(first,page);other_status,other_body=self.complete(second,page)
            self.assertEqual((status,body),(other_status,other_body));self.assertEqual(status,200)
            self.assertNotIn(b'503 Service Unavailable',body)
        self.assertEqual(first.snapshot()['page_gets'],second.snapshot()['page_gets'])
        verify_native.actual_fixture(first.snapshot(),'stock_below')
        verify_native.actual_fixture(second.snapshot(),'metered_below')

    def test_boundary_twenty_fifth_get_exists_but_no_twenty_fifth_reload(self):
        fixture=OwnedFixture('metered_boundary',Path('.'))
        for page in range(6):
            statuses=[self.complete(fixture,page)[0] for _ in range(4)]
            self.assertEqual(statuses,[503,200,200,200])
        self.assertEqual(self.complete(fixture,6)[0],503)
        verify_native.actual_fixture(fixture.snapshot(),'metered_boundary')
        self.complete(fixture,6)
        with self.assertRaisesRegex(AssertionError,'document_page_counts'):
            verify_native.actual_fixture(fixture.snapshot(),'metered_boundary')

    def test_fixture_preserves_stock_thin_and_site_error_guard_preconditions(self):
        for kind in ('stock_below','metered_boundary'):
            fixture=OwnedFixture(kind,Path('.'))
            for page in range(8):
                for status in (503,200):
                    parsed=Text();body=fixture.document(page,status);parsed.feed(body.decode())
                    visible=' '.join(parsed.text)
                    self.assertGreater(len(visible),200)
                    if status==503:
                        self.assertIn('503 Service Unavailable',visible);self.assertLess(len(visible),600)
                    else:self.assertNotIn('503 Service Unavailable',visible)
                    self.assertFalse(any(tag in ('script','form','iframe','input','button') for tag,_ in parsed.tags))
                    for tag,attrs in parsed.tags:
                        if tag=='a':
                            allowed={f'/page/{page+1}'} if kind!='metered_boundary' else {f'/page/{page+1}',f'/page/{max(0,page-1)}'}
                            self.assertIn(attrs['href'],allowed)

    def test_boundary_ordinary_anchor_order_alternates_without_changing_continue_label(self):
        fixture=OwnedFixture('metered_boundary',Path('.'))
        for page in range(7):
            for status in (503,200):
                parsed=Text();body=fixture.document(page,status);parsed.feed(body.decode())
                links=[attrs['href'] for tag,attrs in parsed.tags if tag=='a']
                forward=f'/page/{page+1}';previous=f'/page/{max(0,page-1)}'
                self.assertEqual(links,[forward,previous] if page%2==0 else [previous,forward])
                self.assertEqual(body.count(b'>Continue</a>'),1)

    def test_same_pid_raw_mac_command_binds_without_shell_splitting(self):
        profile=Path('/private/tmp/js.owned/c');binary='/tmp/Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing'
        args=chrome_arguments(binary,profile);sha=PLATFORMS['macos']['binary_sha256']
        process={'pid':10,'arguments':args,'executable':binary,'command':' '.join(args),'executable_sha256':sha}
        native={'pid':10,'command':args,'home_present':False,'environment_keys':['TZ']}
        verify_native.bind_chrome_process(process,native,profile,sha,'macos')
        for field,value in (('pid',11),('command',' '.join(args)+' --no-sandbox')):
            changed=dict(process,**{field:value})
            with self.subTest(field=field),self.assertRaises(AssertionError):
                verify_native.bind_chrome_process(changed,native,profile,sha,'macos')
        changed=copy.deepcopy(process);changed['arguments'].append('--no-sandbox');changed['command']=' '.join(changed['arguments'])
        other=dict(native,command=changed['arguments'])
        with self.assertRaisesRegex(AssertionError,'sandbox_relaxation'):
            verify_native.bind_chrome_process(changed,other,profile,sha,'macos')

    def test_private_environment_and_mac_only_home_omission(self):
        with tempfile.TemporaryDirectory() as root,patch.dict(os.environ,{'PATH':'/bin','LANG':'C.UTF-8','SIMULATED_SECRET':'not-inherit'},clear=True):
            environment=native_probe.scoped_environment(Path(root))
        self.assertNotIn('SIMULATED_SECRET',environment)
        self.assertEqual(native_probe.chrome_environment(environment,'linux'),environment)
        self.assertEqual(native_probe.chrome_environment(environment,'macos'),{key:value for key,value in environment.items() if key!='HOME'})
        self.assertEqual(environment['TZ'],'UTC');self.assertEqual(environment['JEV_RA_LOCALE'],'')

    def test_comparison_uses_exact_frozen_pure_case_functions(self):
        source=Path(__file__).resolve().parent.parent/'cases/native_cases.py'
        tree=ast.parse(source.read_text());own=ast.parse(Path(comparison.__file__).read_text())
        for name in ('comparison_view','compare_below'):
            select=lambda t:next(n for n in t.body if isinstance(n,ast.FunctionDef) and n.name==name)
            self.assertEqual(ast.dump(select(tree),include_attributes=False),ast.dump(select(own),include_attributes=False))
        base={'status':'PASS_NATIVE_DIAGNOSTIC_CASE','case_kind':'stock_below','start_url':'http://127.0.0.1:9001/page/0',
              'fixture_after':{'page_gets':{'0':1,'1':1,'2':1}},'native_result':{'status':'done','run_id':'a','elapsed_ms':1,
                  'speculations':1,'prefetched':1,'steps':[{'operation':'CLICK','total_ms':1,'prefetched':False}]}}
        other=copy.deepcopy(base);other['case_kind']='metered_below';other['native_result']['run_id']='b'
        self.assertEqual(comparison.compare_below(base,other)['status'],'PASS_NATIVE_DIAGNOSTIC_COMPARISON')
        other['native_result']['steps'][0]['operation']='WAIT'
        self.assertEqual(comparison.compare_below(base,other)['status'],'FAIL_NATIVE_DIAGNOSTIC_COMPARISON')

    def test_offline_case_logic_replay_cannot_be_promoted_to_native_pass(self):
        with tempfile.TemporaryDirectory() as directory:
            root=Path(directory);(root/'case').mkdir()
            case={'case_kind':'stock_below','status':'OFFLINE_CASE_LOGIC_REPLAY'}
            host={'platform':'linux','system':'Linux','machine':'x86_64','python':'3.13.5','uid':1001,
                  'github_job':PLATFORMS['linux']['job'],'github_ref':REF,'run_attempt':1,'runner_environment':'github-hosted','github_run_id':'1'}
            files={'native-case.json':{'case_kind':'stock_below','platform':'linux','native_attempts':1,'stock_session_count':1,'bootstrap_error':None},
                   'case.json':case,'case/case.json':case,'browser-observation.json':{},'fixture-events.json':{},'runtime-cleanup.json':{},
                   'native-host.json':host,'launcher-result.json':{'case_kind':'stock_below','native_probe_exit_code':0,'runner_error':None,'cleanup_verified':True}}
            for name,value in files.items():(root/name).write_text(json.dumps(value))
            proof=verify_native.assess(root,'stock_below','linux')
            self.assertEqual(proof['status'],'INCOMPLETE_NATIVE_JEV_STEP_CASE')
            self.assertEqual(proof['errors'][0]['code'],'native_case_assertions_failed')

    def test_verification_retention_never_overwrites_original(self):
        with tempfile.TemporaryDirectory() as directory:
            path=Path(directory)/'verification.json';proof={'status':'INCOMPLETE'}
            verify_native.retain(path,proof);before=path.read_bytes()
            verify_native.retain(path,proof);self.assertEqual(path.read_bytes(),before)
            with self.assertRaisesRegex(AssertionError,'existing_verification_differs'):
                verify_native.retain(path,{'status':'PASS'})
            self.assertEqual(path.read_bytes(),before)

    def test_exact_hosted_jobs_platforms_and_branch(self):
        for selected in ('linux','macos'):
            pin=PLATFORMS[selected]
            environment={'RUNNER_OS':pin['runner_os'],'RUNNER_ARCH':pin['runner_arch'],
                'RUNNER_ENVIRONMENT':'github-hosted','GITHUB_REF':REF,'GITHUB_JOB':pin['job'],
                'GITHUB_RUN_ATTEMPT':'1','GITHUB_RUN_ID':'1','GITHUB_SHA':'a'*40}
            with patch.object(run_native.platform,'system',return_value=pin['system']), \
                 patch.object(run_native.platform,'machine',return_value=pin['machine']), \
                 patch.object(run_native.platform,'mac_ver',return_value=('15.7',('','',''),'')), \
                 patch.object(run_native.platform,'freedesktop_os_release',return_value={'ID':'ubuntu','VERSION_ID':'22.04'}), \
                 patch.object(run_native.os,'getuid',return_value=501),patch.object(run_native.sys,'version_info',(3,13,5)), \
                 patch.object(run_native.platform,'python_version',return_value='3.13.5'):
                self.assertEqual(run_native.host_facts(environment)['platform'],selected)
                with self.assertRaises(AssertionError):run_native.host_facts(dict(environment,GITHUB_REF='refs/heads/main'))
                with self.assertRaises(AssertionError):run_native.host_facts(dict(environment,GITHUB_JOB='unrelated-job'))


if __name__=='__main__':unittest.main()
