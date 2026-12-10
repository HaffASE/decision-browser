"""Offline inputs, exact oracle, offer selection and evidence negative controls."""
import copy
import io
import json
from pathlib import Path
import tempfile
import unittest

from db_mcp import Mcp
from db_observer import exact_browser_rows
from db_support import (BENCHMARK_COUNT_PREFIX,BENCHMARK_DENIAL_MARKER,BENCHMARK_LIMIT_MARKER,
    CANONICAL_LIMITS,DIAGNOSTIC_LIMITS,FEATURE_PATCH_SHA,PLATFORMS,SOURCE,TREE,limits_for,sha,validate_proof)
from fixture import OwnedCase
from responses import offered_response
from verify_installed import benchmark_markers,document_oracle,evidence_records,retain


def fake_proof():
    digest='a'*64;target=PLATFORMS['macos']['target'];bundle='decision-browser-0.4.0-'+target
    return {'status':'PASS','source_commit':SOURCE,'source_tree':TREE,'smoke_pass':True,'private_paths_absent':True,
        'archive_filename':bundle+'.tar.gz','bundle_root':bundle,'archive_sha256':'b'*64,'binary_sha256':digest,
        'bundle_manifest':{'format':1,'version':'0.4.0','target':target,'platform':'darwin','arch':'arm64','file':'decision-browser','sha256':digest},
        'source_patch_sha256':FEATURE_PATCH_SHA,'benchmark_feature':{'enabled':True,'name':'benchmark-step-limit','default':False,
        'patch_sha256':FEATURE_PATCH_SHA,'compile_args':['--no-default-features','--features','benchmark-step-limit'],
        'cargo_compiler_artifact_features':['benchmark-step-limit'],'source_inventory_sha256':'c'*64}}


def snapshot(kind,executed):
    fixture=OwnedCase(kind,Path('.'));rows=[]
    for page in range(executed+1):
        body=fixture.page(page)
        rows.append({'ordinal':page+1,'page':page,'path':f'/page/{page}','status':200,'completed':True,
            'body_sha256':sha(body),'body_bytes':len(body),'started_monotonic_ns':1_000_000_000})
    return {'kind':kind,'errors':[],'fixture_posts':[],'cleanup':{'listener_closed':True,'handlers_joined':True},
            'fixture_gets':rows,'other_gets':['/favicon.ico'],'started_at':1.0}


class ProbeTests(unittest.TestCase):
    def test_canonical_and_explicit_diagnostic_limits(self):
        self.assertEqual(limits_for('ordinary_below'),CANONICAL_LIMITS)
        self.assertEqual(limits_for('diagnostic_boundary'),DIAGNOSTIC_LIMITS)
        self.assertEqual(DIAGNOSTIC_LIMITS,{'max_steps':30,'max_provider_calls':30,'max_seconds':75,'max_input_bytes':131072})

    def test_feature_proof_requires_nondefault_exact_patch_and_cargo_feature(self):
        proof=fake_proof();validate_proof(proof,'ordinary_below','macos')
        for name,value in (('enabled',False),('default',True),('patch_sha256','d'*64),('cargo_compiler_artifact_features',[])):
            changed=copy.deepcopy(proof);changed['benchmark_feature'][name]=value
            with self.subTest(name=name),self.assertRaises(AssertionError):validate_proof(changed,'diagnostic_boundary','macos')
        changed=copy.deepcopy(proof);changed['private_paths_absent']=False
        with self.assertRaises(AssertionError):validate_proof(changed,'ordinary_below','macos')

    def test_private_stock_reference_exception_is_exact_and_local_only(self):
        proof=fake_proof();proof['private_paths_absent']=False;proof['local_only']=True;proof.pop('benchmark_feature')
        proof['archive_sha256']='24f7a70d6eda90388ce4f0a61af97350792550ad64da3aa5af9f395486360228'
        proof['binary_sha256']='3239be289c50b05b8fe8a8ba444ed480c975b24a571054eea849f52be46d3e69'
        proof['bundle_manifest']['sha256']=proof['binary_sha256']
        validate_proof(proof,'stock_boundary','macos')
        for name,value in (('local_only',False),('archive_sha256','d'*64),('private_paths_absent',True)):
            changed=copy.deepcopy(proof);changed[name]=value
            with self.subTest(name=name),self.assertRaises(AssertionError):validate_proof(changed,'stock_boundary','macos')

    def test_exact_get_oracles_count_initial_navigation_separately(self):
        self.assertEqual(len(document_oracle(snapshot('ordinary_below',2),'ordinary_below')),3)
        self.assertEqual(len(document_oracle(snapshot('diagnostic_boundary',24),'diagnostic_boundary')),25)
        self.assertEqual(len(document_oracle(snapshot('stock_boundary',25),'stock_boundary')),26)

    def test_twenty_fifth_dispatch_or_post_cannot_pass_boundary(self):
        with self.assertRaisesRegex(AssertionError,'actual_fixture_get_sequence'):
            document_oracle(snapshot('diagnostic_boundary',25),'diagnostic_boundary')
        changed=snapshot('diagnostic_boundary',24);changed['fixture_posts']=[{'path':'/page/25'}]
        with self.assertRaisesRegex(AssertionError,'fixture_or_listener_failure'):document_oracle(changed,'diagnostic_boundary')
        changed=snapshot('ordinary_below',2);changed['fixture_gets'][1]['completed']=False
        with self.assertRaisesRegex(AssertionError,'actual_document_response'):document_oracle(changed,'ordinary_below')

    def test_authoritative_evidence_bundle_is_decoded_once(self):
        records=['action_trace:'+str(n) for n in range(40)]+[BENCHMARK_COUNT_PREFIX+'24',BENCHMARK_LIMIT_MARKER,BENCHMARK_DENIAL_MARKER]
        raw=['evidence_records:v1='+json.dumps(records),BENCHMARK_COUNT_PREFIX+'24',BENCHMARK_LIMIT_MARKER,BENCHMARK_DENIAL_MARKER]
        decoded=evidence_records(raw);self.assertEqual(decoded,records)
        benchmark_markers(decoded,'diagnostic_boundary')
        self.assertEqual(decoded.count(BENCHMARK_COUNT_PREFIX+'24'),1)
        with self.assertRaises(AssertionError):benchmark_markers(decoded+[BENCHMARK_COUNT_PREFIX+'24'],'diagnostic_boundary')
        with self.assertRaises(AssertionError):evidence_records(raw+raw[:1])
        with self.assertRaises(AssertionError):evidence_records(['x']*33)

    def test_benchmark_markers_preserve_stock_negative_and_below_meaning(self):
        benchmark_markers([BENCHMARK_COUNT_PREFIX+'2',BENCHMARK_LIMIT_MARKER],'ordinary_below')
        benchmark_markers(['goal completed'],'stock_boundary')
        with self.assertRaises(AssertionError):benchmark_markers([BENCHMARK_COUNT_PREFIX+'24',BENCHMARK_LIMIT_MARKER],'diagnostic_boundary')
        with self.assertRaises(AssertionError):benchmark_markers([BENCHMARK_LIMIT_MARKER],'stock_boundary')

    def test_synthetic_choice_is_actual_offered_forward_anchor_25(self):
        label='Click "Continue to checkpoint 25"; path "/page/25"'
        payload={'model':'owned','state':{'page':{'page':{'url':'http://127.0.0.1:9001/page/24','text':'Checkpoint24'}}},
            'questions':{'action':{'type':'choice','criteria':{'c0':label,'c1':'WAIT'}}}}
        response=offered_response('db',payload,25)
        self.assertEqual(response['answers']['action']['choice'],'c0')
        payload['questions']['action']['criteria']['c0']='Click "Previous checkpoint 23"; path "/page/23"'
        with self.assertRaises(ValueError):offered_response('db',payload,25)

    def test_local_response_function_refuses_foreign_origin_and_counts_body_bytes(self):
        with tempfile.TemporaryDirectory() as directory:
            case=OwnedCase('diagnostic_boundary',Path(directory));case.base_url='http://127.0.0.1:9001';case.goal='Owned goal';case.start()
            payload={'model':case.model,'state':{'goal':case.goal,'page':{'page':{'url':case.base_url+'/page/0','text':'Checkpoint0'}}},
                'questions':{'action':{'type':'choice','criteria':{'c0':'Click "Continue to checkpoint 1"; path "/page/1"'}}}}
            row,status,_=case.record_provider(json.dumps(payload).encode());self.assertEqual(status,200)
            self.assertEqual(row['page'],0)
            payload['state']['page']['page']['url']='https://example.org/page/0'
            _,status,_=case.record_provider(json.dumps(payload).encode());self.assertEqual(status,422)

    def test_passive_mac_process_binding_preserves_full_executable_with_spaces(self):
        chrome=Path('/tmp/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing');profile=Path('/tmp/owned/t/decision-browser-rust-cdp-1')
        command=str(chrome)+' --headless=new --user-data-dir='+str(profile)
        result=exact_browser_rows([{'pid':2,'ppid':1,'command':command}],1,profile,chrome)
        self.assertEqual(result[0]['arguments'],[str(chrome),'--headless=new','--user-data-dir='+str(profile)])
        with self.assertRaises(AssertionError):exact_browser_rows([{'pid':2,'ppid':1,'command':command+' --no-sandbox'}],1,profile,chrome)

    def test_passive_linux_process_binding_selects_one_browser_root(self):
        chrome=Path('/tmp/chrome/chrome')
        profile=Path('/tmp/owned/t/decision-browser-rust-cdp-1')
        args=f'{chrome} --user-data-dir={profile}'
        browser={'pid':2,'ppid':1,'command':args+' --remote-debugging-port=0'}
        zygote={'pid':3,'ppid':2,'command':args+' --type=zygote'}
        renderer={'pid':4,'ppid':3,'command':args+' --type=renderer'}
        foreign={'pid':5,'ppid':99,'command':args+' --remote-debugging-port=0'}
        self.assertEqual([row['pid'] for row in exact_browser_rows([browser,zygote,renderer,foreign],1,profile,chrome)],[2])
        self.assertEqual(exact_browser_rows([zygote,renderer,foreign],1,profile,chrome),[])
        second_browser={'pid':6,'ppid':1,'command':args+' --remote-debugging-port=0'}
        with self.assertRaisesRegex(AssertionError,'multiple_exact_owned_chrome_processes'):
            exact_browser_rows([browser,second_browser,zygote,renderer],1,profile,chrome)

    def test_mcp_host_request_is_never_synthetically_answered(self):
        class Process:
            stdin=io.StringIO()
            stdout=io.StringIO(json.dumps({'jsonrpc':'2.0','id':1,'method':'elicitation/create','params':{}})+'\n')
        process=Process();client=Mcp(process)
        with self.assertRaisesRegex(AssertionError,'unexpected_host_request_not_answered'):
            client.tool('start_task',{'request':{}},1)
        self.assertNotIn('reviewed',process.stdin.getvalue())

    def test_original_verification_cannot_be_overwritten(self):
        with tempfile.TemporaryDirectory() as directory:
            path=Path(directory)/'verification.json';value={'status':'INCOMPLETE'}
            retain(path,value);before=path.read_bytes();retain(path,value)
            with self.assertRaises(AssertionError):retain(path,{'status':'PASS'})
            self.assertEqual(before,path.read_bytes())


if __name__=='__main__':unittest.main()
