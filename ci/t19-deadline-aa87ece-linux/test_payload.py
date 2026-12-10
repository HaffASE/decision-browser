"""Offline wall75 integration checks: no sockets, engines, external calls or Git."""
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

from deadline_case import DeadlineCase, GOAL, MODEL, START_PAGE, TARGET_PAGE
from supervisor import DeadlineElapsed, OuterDeadline
import seal_evidence
import validate

HERE=Path(__file__).resolve().parent


def payload(engine,phase):
    page={'url':'http://127.0.0.1:1/start','text':'Ready: checkpoint 2 of 2' if phase==2 else 'Preparing: checkpoint '+str(phase)+' of 2'}
    if engine=='decision-browser':
        state={'goal':GOAL,'page':{'page':page,'recent_actions':['Wait for a changing page']*phase}}
        questions={'action':{'type':'choice','criteria':{'c0':'Click "Continue"; path "/target"','c1':'Wait for a changing page',
                    'c2':'DONE — the requested goal is complete','c3':'UNABLE — the requested goal cannot be completed with available controls'}}}
    else:
        state={'goal':GOAL,'page':page,'recent_actions':[{'kind':'wait','page_changed':True}]*phase}
        questions={'operation':{'type':'choice','criteria':{'CLICK':'Click','WAIT':'Wait','DONE':'Done','BLOCKED':'Blocked'}},
            'click_target':{'type':'choice','criteria':{'e1':'[e1] link Continue'}},'goal_achieved':{'type':'noul'}}
    return {'model':MODEL,'state':state,'questions':questions}


class Tests(unittest.TestCase):
    def test_exact_public_packet_and_frozen_dependencies(self):
        validate.handoff(HERE)
        self.assertEqual(validate.sha((HERE/'requirements-linux.txt').read_bytes()),validate.LOCK_SHA)
        self.assertEqual(validate.LIMITS,{'max_steps':24,'max_provider_calls':12,'max_seconds':75,'max_input_bytes':131072})

    def test_changed_or_extra_payload_fails(self):
        for extra in (False,True):
            with tempfile.TemporaryDirectory() as temp:
                root=Path(temp).resolve()/'payload';shutil.copytree(HERE,root)
                (root/('extra' if extra else 'probe.py')).write_text('changed')
                with self.assertRaises(AssertionError):validate.handoff(root)

    def test_public_paths_and_stock_chrome_flags(self):
        for path in HERE.iterdir():
            self.assertTrue(path.is_file());self.assertFalse(path.is_symlink())
            self.assertIsNone(re.search(rb'/(?:Users|home)/[A-Za-z0-9._-]+/',path.read_bytes()),path.name)
        for flag in ('--no-sandbox','--disable-setuid-sandbox','--ignore-certificate-errors','--disable-web-security'):
            self.assertNotIn(flag,validate.chrome_arguments('/tmp/owned/chrome',Path('/tmp/owned/c')))

    def test_native_timer_starts_once_before_first_operation_without_injection(self):
        source=(HERE/'probe.py').read_text();tree=ast.parse(source)
        for name,tool in (('run_db','start_task'),('run_jev','browser_open')):
            node=next(n for n in tree.body if isinstance(n,ast.FunctionDef) and n.name==name)
            text=ast.get_source_segment(source,node);self.assertEqual(text.count('case.start()'),1)
            self.assertLess(text.index('case.start()'),text.index("bounded_tool(mcp,deadline,'"+tool+"'"))
        self.assertIn('timeout_seconds=75.0',source);self.assertNotIn('clock=',source);self.assertNotIn('sleeper=',source)
        self.assertIn("assert args.late",source)
        self.assertIn("JEV_RA_MAX_STEPS='24',JEV_RA_MAX_DECISIONS='12',JEV_RA_TIMEOUT_S='75'",source)
        self.assertIn("dict(environment,JEV_RA_VIEWPORT='900x557')",source)
        self.assertNotIn('present_admission',source)

    def test_exactly_two_fresh_late_cases_and_original_ci_interface(self):
        source=(HERE/'run_native.py').read_text()
        self.assertIn("for engine in ('decision-browser','jev-ra')",source)
        self.assertIn('for late in (True,):',source);self.assertIn('assert len(case_records)==2',source)
        self.assertIn("tempfile.mkdtemp(prefix='jd.'",source)
        self.assertIn("not env.get('GH_TOKEN') and not env.get('GITHUB_TOKEN')",source)
        self.assertEqual(validate.JOB,'t19-deadline-linux-amd64')
        self.assertEqual(validate.REF,'refs/heads/codex/t19-deadline-aa87ece-linux-keyless-wall75-20261210')

    def test_real_clock_default_and_pure_injected_schedule_unit(self):
        for engine in ('decision-browser','jev-ra'):
            with tempfile.TemporaryDirectory() as temp:
                now=[100.0]
                def advance(seconds):now[0]+=seconds
                case=DeadlineCase('db' if engine=='decision-browser' else 'jev',True,Path(temp),clock=lambda:now[0],sleeper=advance)
                case.fixture_url='http://127.0.0.1:1/start';case.target_url='http://127.0.0.1:1/target'
                case.server=object()  # No listener: this unit exercises only the direct handler and gate.
                deadline=case.start();self.assertEqual(deadline.started_at,100.0)
                with self.assertRaises(RuntimeError):case.start()
                for phase in (0,1,2):
                    data=payload(engine,phase);raw=json.dumps(data).encode();row={'ordinal':phase+1}
                    if phase<2:
                        response=case.record_provider(raw,row)
                        self.assertEqual(row['operation'],'WAIT')
                        if engine=='decision-browser':self.assertEqual(response['answers']['action']['type'],'choice')
                    else:
                        with self.assertRaises(DeadlineElapsed):case.record_provider(raw,row)
                        self.assertEqual(row['operation'],'CLICK')
                    self.assertEqual(row['scripted_response_ready_elapsed_seconds'],(28.0,52.0,76.0)[phase])
                    self.assertEqual(row['completed_wait_actions'],phase)
                self.assertFalse(case.gate.snapshot()['responses'][-1]['released_to_caller'])
                self.assertEqual(deadline.started_at,100.0)
                self.assertTrue(case.injected_test_clock)
        with tempfile.TemporaryDirectory() as temp:
            default=DeadlineCase('db',True,Path(temp));self.assertFalse(default.injected_test_clock)
            with self.assertRaises(ValueError):DeadlineCase('db',True,Path(temp),timeout_seconds=12)

    def test_raw_wait_history_is_independent_of_request_count(self):
        for engine in ('decision-browser','jev-ra'):
            data=payload(engine,1)
            self.assertEqual(validate.raw_wait_phase(data,engine)[0],1)
            self.assertEqual(validate.raw_wait_phase(copy.deepcopy(data),engine)[0],1)
            data=payload(engine,3)
            with self.assertRaises(AssertionError):validate.raw_wait_phase(data,engine)

    def test_no_click_without_actual_observed_ready(self):
        for engine in ('decision-browser','jev-ra'):
            with tempfile.TemporaryDirectory() as temp:
                case=DeadlineCase('db' if engine=='decision-browser' else 'jev',True,Path(temp))
                case.fixture_url='http://127.0.0.1:1/start';case.target_url='http://127.0.0.1:1/target'
                data=payload(engine,2)
                page=data['state']['page']['page'] if engine=='decision-browser' else data['state']['page']
                page['text']='Preparing'
                with self.assertRaises(ValueError):case.scripted_response(data)

    def test_premature_and_other_native_failures_remain_incomplete(self):
        started=1_000_000_000
        wire={'started_monotonic_ns':started,'provider_http':[],'deadline_events':[]}
        for seconds,kind,message,expected in ((25,'TimeoutError','stock provider timeout','INCOMPLETE_PREMATURE_NATIVE_TERMINAL_OR_ERROR'),
            (75,'TimeoutError','stock provider timeout','INCOMPLETE_NATIVE_ERROR_AT_OR_AFTER_CUTOFF'),
            (75,'TimeoutError','original browser_run observation timeout 70s','OBSERVED_COMMON_75_SECOND_CUTOFF'),
            (75,'DeadlineElapsed','Original deadline elapsed during before_get_task','OBSERVED_COMMON_75_SECOND_CUTOFF')):
            native={'bootstrap_error':None,'observed':{'native_result':None,'original_error':{'type':kind,'message':message,'monotonic_ns':started+seconds*1_000_000_000}}}
            self.assertEqual(validate.classify_observation(native,wire)['status'],expected)
        wire['deadline_events']=[{'accepted':True}]
        self.assertFalse(validate.classify_observation(native,wire)['accepted_shared_cutoff'])

    def test_original_native_response_is_retained_without_transform(self):
        source=ast.parse((HERE/'probe.py').read_text());node=next(n for n in source.body if isinstance(n,ast.FunctionDef) and n.name=='retained_tool_response')
        namespace={};exec(compile(ast.Module(body=[node],type_ignores=[]),'retainer','exec'),namespace)
        class Client:
            methods=['initialize','tools/list','browser_open','browser_run','browser_close']
            received=[{'id':4,'result':{'status':'blocked','reason':'original native error'}},{'id':5,'result':{'ok':True}}]
        self.assertIs(namespace['retained_tool_response'](Client(),'browser_run'),Client.received[0])

    def test_native_output_at_cutoff_is_retained_and_rejected(self):
        tree=ast.parse((HERE/'probe.py').read_text());node=next(n for n in tree.body if isinstance(n,ast.FunctionDef) and n.name=='bounded_tool')
        namespace={'time':__import__('time'),'DeadlineElapsed':DeadlineElapsed}
        exec(compile(ast.Module(body=[node],type_ignores=[]),'bounded-tool','exec'),namespace)
        now=[100.0];deadline=OuterDeadline(75,clock=lambda:now[0]);original={'status':'original late output'}
        class Client:
            def tool(self,name,args,timeout):now[0]=175.0;return original
        client=Client()
        with self.assertRaises(DeadlineElapsed):namespace['bounded_tool'](client,deadline,'browser_run',{})
        self.assertIs(client.dispatch[0]['rejected_output_after_cutoff'],original)

    def test_early_upload_marker_and_missing_proof_fail_closed(self):
        with tempfile.TemporaryDirectory() as temp,redirect_stdout(io.StringIO()):
            root=seal_evidence.initialize(Path(temp).resolve());self.assertEqual(root.name,'t19-deadline-linux-evidence')
            self.assertEqual(seal_evidence.seal(Path(temp),0),1);self.assertTrue((root/'SHA256SUMS').is_file())

    def synthetic_case(self,root,engine):
        root.mkdir(parents=True,exist_ok=True);started=1_000_000_000;rows=[];responses=[];total=0
        for phase in (0,1,2):
            data=payload(engine,phase);raw=json.dumps(data).encode();ordinal=phase+1;total+=len(raw)
            (root/('provider-request-'+str(ordinal)+'.json')).write_bytes(raw)
            with tempfile.TemporaryDirectory() as temp:
                case=DeadlineCase('db' if engine=='decision-browser' else 'jev',True,Path(temp))
                case.fixture_url='http://127.0.0.1:1/start';case.target_url='http://127.0.0.1:1/target'
                body,operation,label,_,due=case.scripted_response(data)
            received=(4.2,28.2,52.2)[phase]
            rows.append({'ordinal':ordinal,'bytes':len(raw),'sha256':validate.sha(raw),'operation':operation,'scripted_response':body,
                'completed_wait_actions':phase,'scheduled_ready_elapsed_seconds':due,'received_monotonic_ns':started+int(received*1e9),
                'handler_started_monotonic_ns':started+int(received*1e9),'scripted_response_ready_monotonic_ns':started+int(due*1e9),
                'scripted_response_ready_elapsed_seconds':due,'released_model_response':phase<2,'response_status':200 if phase<2 else 409,
                'refusal':None if phase<2 else 'DeadlineElapsed','client_write':'written' if phase<2 else 'client_disconnected'})
            responses.append({'incoming_ordinal':ordinal,'elapsed_seconds':due,'released_to_caller':phase<2})
        wire={'engine':'db' if engine=='decision-browser' else 'jev','late':True,'timeout_seconds':75.0,'shortened_diagnostic':False,
            'injected_test_clock':False,'first_document_not_before_seconds':4.0,'wait_reply_schedule_seconds':[28.0,52.0],'click_reply_at_seconds':76.0,
            'goal':GOAL,'model':MODEL,'start_page_sha256':validate.sha(START_PAGE),'target_page_sha256':validate.sha(TARGET_PAGE),
            'fixture_url':'http://127.0.0.1:1/start','target_url':'http://127.0.0.1:1/target','started_monotonic_ns':started,
            'fixture_effect_posts':[],'provider_errors':[],'fixture_gets':[{'path':'/start','monotonic_ns':started+1,'response_finished_elapsed_seconds':4.0,'response_status':200}],
            'listener_cleanup':{'closed':True,'handlers_joined':True,'listener_thread_alive':False,'finished_monotonic_ns':started+77_000_000_000},
            'gate':{'requests':{'admitted_model_handler_requests':3,'admitted_model_handler_bytes':total,'incoming_requests':3,'incoming_request_bytes':total},'responses':responses},
            'provider_http':rows,'deadline_events':[]}
        error={'type':'DeadlineElapsed','message':'Original deadline elapsed during before_get_task','monotonic_ns':started+75_000_000_000}
        first='start_task' if engine=='decision-browser' else 'browser_open'
        observed={'native_result':None,'original_error':error,'methods':[first],'dispatch':[{'tool':first,'sent_monotonic_ns':started+1,'elapsed_seconds':0.0}],
            'registration_uninstalled':True,'viewport_configuration':{'JEV_RA_VIEWPORT':'900x557','scope':'mcp_child_only'},
            'native_cleanup_output':{'reason':'original native/cancel output'}}
        native={'engine':engine,'late':True,'native_attempts':1,'diagnostic_seconds':75.0,'product_configured_limits':validate.LIMITS,
            'bootstrap_error':None,'observed':observed,'owned_processes_remaining':[],'profiles_remaining':[],'external_provider_calls':0,'paid_calls':0,'scored_t19_trials':0,
            'processes':[{'role':'chrome','command':validate.chrome_arguments('/tmp/owned/chrome',Path('/tmp/owned/c'))}],
            'physical_input_claim_limit':'Only observed effects, no direct physical input claim.'}
        native['native_observation']=validate.classify_observation(native,wire)
        files={'native-case.json':native,'independent-case.json':wire,'deadline-case.json':wire,'original-error-before-cleanup.json':error,
            'installed.json':{'installed_sha256':validate.BINARY_SHA,'launched_registered_command':True,'registration':{'args':['serve','--admission','task_scope']}},
            'request.json':{'limits':validate.LIMITS,'mode':'isolated','goal':GOAL},
            'browser-observation.json':{'processes':[{'executable_sha256':validate.CHROME_BINARY_SHA}],'cdp_version':{'Browser':'Chrome/160.0.8195.19'}},
            'browser-version.json':{'Browser':'Chrome/160.0.8195.19'}}
        for name,value in files.items():(root/name).write_text(json.dumps(value))
        return files

    def test_both_native_case_schema_and_cleanup_output_scope(self):
        for engine in ('decision-browser','jev-ra'):
            with tempfile.TemporaryDirectory() as temp:
                root=Path(temp);self.synthetic_case(root,engine);proof=validate.validate_case(root,engine)
                self.assertEqual(proof['status'],'PASS_NATIVE_COMMON_75_SECOND_RESPONSE_OBSERVATION_CUTOFF')
                self.assertEqual(proof['native_own_output_retained_during_cleanup'],{'reason':'original native/cancel output'})

    def test_early_or_unobserved_response_and_effects_are_rejected(self):
        for change in ('document','wait','click','active_gap','injected','premature','history','target','raw'):
            with self.subTest(change=change),tempfile.TemporaryDirectory() as temp:
                root=Path(temp);files=self.synthetic_case(root,'decision-browser');wire=files['independent-case.json'];native=files['native-case.json']
                if change=='document':wire['fixture_gets'][0]['response_finished_elapsed_seconds']=3.99
                elif change=='wait':wire['provider_http'][0]['scripted_response_ready_elapsed_seconds']=27.99
                elif change=='click':wire['provider_http'][2]['scripted_response_ready_elapsed_seconds']=75.99
                elif change=='active_gap':wire['provider_http'][0]['handler_started_monotonic_ns']=wire['started_monotonic_ns']
                elif change=='injected':wire['injected_test_clock']=True
                elif change=='premature':native['observed']['original_error']['monotonic_ns']=wire['started_monotonic_ns']+25_000_000_000
                elif change=='history':wire['provider_http'][2]['completed_wait_actions']=1
                elif change=='target':wire['fixture_gets'].append({'path':'/target','monotonic_ns':wire['started_monotonic_ns']+1})
                else:(root/'provider-request-3.json').write_text('changed')
                files['deadline-case.json']=wire;native['native_observation']=validate.classify_observation(native,wire)
                for name,value in files.items():(root/name).write_text(json.dumps(value))
                with self.assertRaises(AssertionError):validate.validate_case(root,'decision-browser')

    def test_full_two_case_proof_and_no_general_t19_claim(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp);runs=[]
            for engine in ('decision-browser','jev-ra'):
                name=engine+'-late';self.synthetic_case(root/'cases'/name,engine)
                runs.append({'name':name,'native_attempts':1,'exit_code':0,'runtime':'/tmp/owned-'+engine})
            files={'native-host.json':{'system':'Linux','machine':'x86_64','ubuntu':'22.04','uid':1001,'github_job':validate.JOB,
                    'github_run_attempt':1,'source_commit':validate.SOURCE,'source_tree':validate.TREE},
                'chrome-input.json':{'download':{'sha256':validate.CHROME_ARCHIVE_SHA},'extracted':{'binary_sha256':validate.CHROME_BINARY_SHA},'sandbox_disabled':False},
                'dependency-verification.json':{'jev_ra_wheel_sha256':validate.WHEEL_SHA,'installed':{'jev-ra':{'version':'0.2.8'},'browser-harness':{'version':'0.1.13'}}},
                'case-runs.json':runs,'runtime-cleanup.json':{'remaining_owned_processes':[],'all_owned_roots_removed':True}}
            for name,value in files.items():(root/name).write_text(json.dumps(value))
            proof=validate.validate(root);self.assertEqual(len(proof['cases']),2)
            self.assertFalse(proof['direct_physical_input_cutoff_proven']);self.assertFalse(proof['step_cap_or_general_t19_proven'])


if __name__=='__main__':unittest.main()
