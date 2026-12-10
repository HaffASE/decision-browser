"""Offline limit/control regressions. No sockets, browser, models or native clients."""
import hashlib
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import jev_probe
import jev_run
from jev_support import CHROME_SHA, LIMITS, REQUIREMENTS_SHA, WHEEL_SHA, requirements
from deadline_case import DeadlineCase, GOAL, MODEL
from supervisor import DeadlineElapsed, OuterDeadline
from wire_cap_case import WireCapCase
from wire_limiter import Limits, LoopbackMeter


class Clock:
    def __init__(self):self.value=0.0
    def __call__(self):return self.value
    def sleep(self,seconds):self.value+=seconds


def wire_payload():
    return {'model':'t19-owned-wire-cap','state':{'page':{'text':'Checkpoint0','url':'http://127.0.0.1:9001/start'}},
        'questions':{'operation':{'type':'choice','criteria':{'CLICK':'Click','DONE':'Done','WAIT':'Wait'}},
                     'click_target':{'type':'choice','criteria':{'r1':'[r1] link Continue to checkpoint 1'}}}}


class JevLimitTests(unittest.TestCase):
    def test_pinned_stock_dependencies_and_original_limits(self):
        data=Path(__file__).with_name('jev_requirements.txt').read_bytes()
        self.assertEqual(hashlib.sha256(data).hexdigest(),REQUIREMENTS_SHA)
        pins=requirements(data)
        self.assertEqual(pins['jev-ra'],{'version':'0.2.8','sha256':[WHEEL_SHA]})
        self.assertEqual(pins['browser-harness']['version'],'0.1.13')
        self.assertEqual(LIMITS,{'max_steps':24,'max_provider_calls':12,'max_seconds':75,'max_input_bytes':131072})

    def test_scoped_environment_does_not_inherit_credentials_or_policy(self):
        ambient={'PATH':'/bin','LANG':'en_US.UTF-8','TERM':'dumb','HOME':'/user/private',
                 'SIMULATED_SECRET':'never-inherit','JEV_RA_PREFETCH':'0','JEV_RA_RETRIES':'0'}
        with tempfile.TemporaryDirectory() as temporary,patch.dict(os.environ,ambient,clear=True):
            private=jev_probe.scoped_environment(Path(temporary))
        self.assertNotIn('SIMULATED_SECRET',private)
        self.assertNotIn('JEV_RA_PREFETCH',private)
        self.assertNotIn('JEV_RA_RETRIES',private)
        self.assertEqual(private['TZ'],'UTC')
        self.assertEqual(private['JEV_RA_LOCALE'],'')
        self.assertNotEqual(private['HOME'],ambient['HOME'])
        self.assertEqual(jev_probe.chrome_environment(private),{key:value for key,value in private.items() if key!='HOME'})
        self.assertIn('HOME',private)

    def test_wall75_original_start_and_late_output_rejected(self):
        clock=Clock()
        deadline=OuterDeadline(75,clock=clock)
        class Mcp:
            def tool(self,name,args,timeout):
                clock.sleep(4 if name=='browser_open' else 71.1)
                return {'original_tool':name}
        mcp=Mcp()
        jev_probe.bounded_tool(mcp,deadline,'browser_open',{})
        with self.assertRaises(DeadlineElapsed):
            jev_probe.bounded_tool(mcp,deadline,'browser_run',{})
        self.assertEqual(deadline.started_at,0)
        self.assertEqual(mcp.dispatch[1]['elapsed_seconds'],4)
        self.assertEqual(mcp.dispatch[1]['rejected_output_after_cutoff'],{'original_tool':'browser_run'})
        self.assertEqual(deadline.events,[])

    def test_wall75_actual_late_click_handler_withholds_response(self):
        clock=Clock()
        with tempfile.TemporaryDirectory() as directory:
            case=DeadlineCase('jev',True,Path(directory),75,clock=clock,sleeper=clock.sleep)
            case.server=object()  # No listener is started in this offline test.
            case.fixture_url='http://127.0.0.1:9001/start';case.target_url='http://127.0.0.1:9001/target'
            case.start()
            payload=wire_payload()
            payload['model']=MODEL
            payload['questions']['click_target']['criteria']['r1']='[r1] link Continue'
            payload['state']={'goal':GOAL,'page':{'url':case.fixture_url,'text':'Ready: checkpoint 2 of 2'},
                              'recent_actions':[{'kind':'wait'},{'kind':'wait'}]}
            row={}
            with self.assertRaises(DeadlineElapsed):
                case.record_provider(json.dumps(payload).encode(),row)
            self.assertEqual(clock.value,76)
            self.assertEqual(row['operation'],'CLICK')
            self.assertEqual(row['scheduled_ready_elapsed_seconds'],76)
            self.assertFalse(case.gate.snapshot()['responses'][0]['released_to_caller'])
            with self.assertRaises(RuntimeError):case.start()

    def test_attempts_count_stock_retry_bodies_and_deny_thirteenth(self):
        clock=Clock()
        with tempfile.TemporaryDirectory() as directory:
            case=WireCapCase('jev','attempts',Path(directory))
            case.meter=LoopbackMeter(Limits(12,131072,75),clock(),clock=clock)
            payload=wire_payload()
            for ordinal in range(12):
                payload['checkpoint']=ordinal//2
                row,status,_=case.record_provider(json.dumps(payload).encode())
                self.assertEqual(status,503 if ordinal%2==0 else 200)
                self.assertTrue(row['handler_called'])
            row,status,_=case.record_provider(json.dumps(payload).encode())
            self.assertEqual(status,409)
            self.assertEqual(row['reservation']['outcome'],'attempt_limit')
            self.assertFalse(row['handler_called'])
            self.assertEqual(case.meter.snapshot()['admitted_model_handler_requests'],12)

    def test_bytes_count_exact_cumulative_wire_bodies_before_handler(self):
        clock=Clock()
        with tempfile.TemporaryDirectory() as directory:
            case=WireCapCase('jev','bytes',Path(directory))
            case.meter=LoopbackMeter(Limits(12,131072,75),clock(),clock=clock)
            payload=wire_payload();payload['padding']=''
            payload['padding']='x'*(131072-len(json.dumps(payload).encode()))
            raw=json.dumps(payload).encode()
            self.assertEqual(len(raw),131072)
            row,status,_=case.record_provider(raw)
            self.assertEqual(status,200)
            row,status,_=case.record_provider(b'0')
            self.assertEqual(status,409)
            self.assertEqual(row['reservation']['outcome'],'byte_limit')
            self.assertFalse(row['handler_called'])
            self.assertEqual(case.meter.snapshot()['incoming_request_bytes'],131073)
            self.assertEqual(case.meter.snapshot()['admitted_model_handler_bytes'],131072)

    def test_wire_native_error_envelope_is_preserved(self):
        clock=Clock();window=OuterDeadline(75,clock=clock)
        original={'isError':True,'content':[{'type':'text','text':'original native failure'}]}
        class Mcp:
            def call(self,*args):clock.sleep(.1);return original
        mcp=Mcp()
        self.assertIs(jev_probe.raw_tool(mcp,window,'browser_run',{}),original)
        self.assertEqual(mcp.native_outputs[0]['original_response'],original)
        self.assertTrue(mcp.native_outputs[0]['accepted_before_cutoff'])
        with self.assertRaises(AssertionError):jev_probe.decoded_tool(mcp,window,'browser_open',{})
        self.assertEqual(mcp.native_outputs[1]['original_response'],original)

    def test_exact_hosted_branch_job_and_platform_gate(self):
        env={'RUNNER_OS':'macOS','RUNNER_ARCH':'ARM64','RUNNER_ENVIRONMENT':'github-hosted',
             'GITHUB_REF':'refs/heads/codex/t19-macos-limits-aa87ece-keyless-20261210',
             'GITHUB_JOB':'t19-shared-macos-arm64','GITHUB_RUN_ATTEMPT':'1','GITHUB_RUN_ID':'1'}
        with patch.object(jev_run.platform,'system',return_value='Darwin'),patch.object(jev_run.platform,'machine',return_value='arm64'), \
             patch.object(jev_run.platform,'mac_ver',return_value=('15.7',('','',''),'')), \
             patch.object(jev_run.os,'getuid',return_value=501),patch.object(jev_run.sys,'version_info',(3,13,5)):
            jev_run.host_gate(env)
            for key,value in (('GITHUB_REF','refs/heads/main'),('GITHUB_RUN_ATTEMPT','2'),('RUNNER_ENVIRONMENT','self-hosted')):
                with self.subTest(key=key),self.assertRaises(AssertionError):jev_run.host_gate(dict(env,**{key:value}))


if __name__=='__main__':
    unittest.main()
