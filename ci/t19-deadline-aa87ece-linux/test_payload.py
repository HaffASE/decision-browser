"""Hermetic cap integration tests; no sockets, browser, subprocess runtime or Git."""
import ast
from contextlib import redirect_stdout, contextmanager
import copy
import io
import json
from pathlib import Path
import tempfile
import types
import unittest

from supervisor import DeadlineElapsed
from wire_cap_case import WireCapCase, MODEL, GOAL
from wire_limiter import Limits,LoopbackMeter
import seal_evidence
import validate

HERE=Path(__file__).resolve().parent


def body(engine):
    page={'url':'http://127.0.0.1:1/start','text':'Checkpoint 0. Continue'}
    if engine=='db':
        questions={'action':{'type':'choice','criteria':{'c0':'Click "Continue"; path "/page/1"','c1':'DONE — the requested goal is complete'}}}
        state={'page':{'page':page},'goal':GOAL}
    else:
        questions={'operation':{'type':'choice','criteria':{'CLICK':'Click','DONE':'Done','WAIT':'Wait'}},
                   'click_target':{'type':'choice','criteria':{'e1':'[e1] link Continue'}}}
        state={'page':page,'goal':GOAL}
    return {'model':MODEL,'questions':questions,'state':state}


def raw_body(engine,size=None):
    value=body(engine)
    if size is not None:
        value['padding']='';raw=json.dumps(value,separators=(',',':')).encode()
        value['padding']='x'*(size-len(raw))
    raw=json.dumps(value,separators=(',',':')).encode()
    assert size is None or len(raw)==size
    return raw


def synthetic_wire(root,engine,mode,count=1,size=None):
    case=WireCapCase(engine,mode,root);case.started_at=0.0
    case.meter=LoopbackMeter(Limits(12,131072,75),0.0,clock=lambda:0.0)
    case.gets=[{'path':'/start','monotonic_ns':1}]
    case.cleanup={'listener_closed':True,'handlers_joined':True}
    raw=raw_body(engine,size)
    for index in range(1,count+1):
        with case.lock:
            row,status,response=case.record_provider(raw)
            encoded=json.dumps(response,ensure_ascii=False,separators=(',',':')).encode()
            row.update(http_status=status,response_sha256=validate.sha(encoded),response_bytes=len(encoded),ready_monotonic_ns=index*100,
                       finished_monotonic_ns=index*100+1,client_write=True)
            (root/('provider-response-'+str(index)+'.json')).write_bytes(encoded)
    result=case.snapshot();(root/'wire-cap-case.json').write_text(json.dumps(result));return result


class Tests(unittest.TestCase):
    def test_owned_context_enters_and_reaps_fake_process_without_launch(self):
        tree=ast.parse((HERE/'probe.py').read_text())
        node=next(node for node in tree.body if isinstance(node,ast.FunctionDef) and node.name=='owned')
        self.assertEqual([item.id for item in node.decorator_list],['contextmanager'])
        for raises in (False,True):
            with self.subTest(raises=raises),tempfile.TemporaryDirectory() as temp:
                root=Path(temp);created=[]
                class FakeProcess:
                    pid=4242
                    returncode=0
                    def __init__(self):self.stdin=io.StringIO();self.waits=0
                    def poll(self):return 0
                    def wait(self,timeout):self.waits+=1;return 0
                def launch(arguments,**kwargs):
                    self.assertEqual(arguments,['owned-dummy'])
                    self.assertEqual(kwargs['env'],{'OWNED':'dummy'})
                    self.assertEqual(kwargs['cwd'],root)
                    self.assertTrue(kwargs['start_new_session'])
                    process=FakeProcess();created.append(process);return process
                def unexpected_signal(*args):raise AssertionError('fake completed process must not be signaled')
                namespace={'contextmanager':contextmanager,'subprocess':types.SimpleNamespace(Popen=launch,PIPE=-1,DEVNULL=-3,TimeoutExpired=TimeoutError),
                           'os':types.SimpleNamespace(killpg=unexpected_signal),'signal':types.SimpleNamespace(SIGTERM=15,SIGKILL=9)}
                exec(compile(ast.Module(body=[node],type_ignores=[]),'owned-regression','exec'),namespace)
                records=[]
                def exercise():
                    with namespace['owned'](['owned-dummy'],'mcp',{'OWNED':'dummy'},root,root,records,stdio=True) as process:
                        self.assertIs(process,created[0])
                        if raises:raise RuntimeError('owned sentinel original exception')
                if raises:
                    with self.assertRaisesRegex(RuntimeError,'owned sentinel original exception'):exercise()
                else:exercise()
                self.assertEqual(len(created),1);self.assertTrue(created[0].stdin.closed);self.assertGreaterEqual(created[0].waits,1)
                self.assertEqual(records[0]['exit_code'],0);self.assertEqual(records[0]['cleanup_signals'],[])
                self.assertTrue((root/'mcp.stderr').is_file())

    def test_exact_pinned_packet_and_caps(self):
        validate.handoff(HERE)
        self.assertEqual(validate.LIMITS,{'max_steps':24,'max_provider_calls':12,'max_seconds':75,'max_input_bytes':131072})
        self.assertEqual(validate.REF,'refs/heads/codex/t19-wire-cap-aa87ece-linux-keyless-v2-20261210')

    def test_exact_body_hashes_and_before_after_delta_replay(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp);wire=synthetic_wire(root,'jev','attempts',13)
            metrics=validate.replay_wire(root,wire)
            self.assertEqual(metrics['incoming_requests'],13);self.assertEqual(metrics['admitted_model_handler_requests'],12)
            self.assertEqual(metrics['denied_outcomes'],['attempt_limit'])
            self.assertEqual([row['http_status'] for row in wire['provider_http'][:2]],[503,200])
            self.assertEqual(wire['provider_http'][0]['body_sha256'],wire['provider_http'][1]['body_sha256'])

    def test_actual_cumulative_raw_bytes_separate_from_attempt_count(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp);wire=synthetic_wire(root,'jev','bytes',2,70000)
            metrics=validate.replay_wire(root,wire)
            self.assertEqual(metrics['incoming_request_bytes'],140000);self.assertEqual(metrics['admitted_model_handler_bytes'],70000)
            self.assertEqual(metrics['denied_outcomes'],['byte_limit']);self.assertEqual(metrics['admitted_model_handler_requests'],1)

    def test_bad_raw_response_or_meter_delta_cannot_pass(self):
        for change in ('request','response','before','after','handler'):
            with self.subTest(change=change),tempfile.TemporaryDirectory() as temp:
                root=Path(temp);wire=synthetic_wire(root,'db','attempts')
                if change=='request':(root/'provider-request-1.json').write_text('changed')
                elif change=='response':(root/'provider-response-1.json').write_text('changed')
                elif change=='before':wire['provider_http'][0]['before']['incoming_requests']=1
                elif change=='after':wire['provider_http'][0]['after']['admitted_model_handler_bytes']+=1
                else:wire['provider_http'][0]['handler_called']=False
                with self.assertRaises(AssertionError):validate.replay_wire(root,wire)

    def test_original_case_clock_starts_once_before_native_dispatch(self):
        source=(HERE/'probe.py').read_text();tree=ast.parse(source)
        for name,first in (('run_db','start_task'),('run_jev','browser_open')):
            node=next(node for node in tree.body if isinstance(node,ast.FunctionDef) and node.name==name)
            text=ast.get_source_segment(source,node)
            self.assertEqual(text.count('case.start()'),1)
            self.assertLess(text.index('case.start()'),text.index("'"+first+"'"))
            self.assertIn('OriginalWindow(started)',text)
        selected=[node for node in tree.body if isinstance(node,(ast.ClassDef,ast.FunctionDef)) and node.name in ('OriginalWindow','raw_tool')]
        now=[123.0];namespace={'time':types.SimpleNamespace(monotonic=lambda:now[0],monotonic_ns=lambda:int(now[0]*1e9)),
                             'SECONDS':75.0,'DeadlineElapsed':DeadlineElapsed}
        exec(compile(ast.Module(body=selected,type_ignores=[]),'original-clock','exec'),namespace)
        window=namespace['OriginalWindow'](123.0)
        original={'isError':True,'content':[{'text':'original late native error'}]}
        class Client:
            def call(self,*args):now[0]=198.0;return original
        client=Client()
        with self.assertRaises(DeadlineElapsed):namespace['raw_tool'](client,window,'browser_run',{})
        self.assertEqual(window.started_at,123.0);self.assertIs(client.native_outputs[0]['original_response'],original)
        self.assertFalse(client.native_outputs[0]['accepted_before_cutoff'])

    def native(self,engine,mode,result=None):
        return {'engine':engine,'mode':mode,'bootstrap_error':None,'observed':{'native_returned':True,'wrapper_error':None,'native_result':result}}

    def test_db_native_call_cap_requires_original_terminal_and_raw_consistency(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp);wire=synthetic_wire(root,'db','attempts',12);metrics=validate.replay_wire(root,wire)
            result={'pending_proposal':None,'result':{'terminal':'limit_exceeded','reason':'budget_limit','evidence':['budget:exhausted=provider_calls'],
                    'usage':{'calls':12,'input_bytes':metrics['admitted_model_handler_bytes'],'steps':12}}}
            proof=validate.classify_native(self.native('decision-browser','attempts',result),wire,metrics)
            self.assertEqual(proof['status'],'PASS_NATIVE_CAP_OBSERVED_SHARED_DENIAL_UNEXERCISED')
            self.assertEqual(proof['actual_native_limit'],'provider_calls');self.assertFalse(proof['shared_denial_exercised'])
            missing_clock=dict(metrics,meter_started=False)
            self.assertFalse(validate.classify_native(self.native('decision-browser','attempts',result),wire,missing_clock)['complete'])
            for change in ('reason','calls','bytes','evidence'):
                wrong=copy.deepcopy(result)
                if change=='reason':wrong['result']['reason']='execution_failed'
                elif change=='calls':wrong['result']['usage']['calls']=11
                elif change=='bytes':wrong['result']['usage']['input_bytes']+=1
                else:wrong['result']['evidence']=['budget:exhausted=steps']
                self.assertFalse(validate.classify_native(self.native('decision-browser','attempts',wrong),wire,metrics)['complete'])

    def test_db_pretransport_input_cap_is_not_claimed_as_shared_denial(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp);wire=synthetic_wire(root,'db','bytes',1,70000);metrics=validate.replay_wire(root,wire)
            result={'pending_proposal':None,'result':{'terminal':'limit_exceeded','reason':'budget_limit','evidence':['budget:exhausted=input_bytes'],
                    'usage':{'calls':2,'input_bytes':70000,'steps':1}}}
            proof=validate.classify_native(self.native('decision-browser','bytes',result),wire,metrics)
            self.assertTrue(proof['complete']);self.assertEqual(proof['actual_native_limit'],'input_bytes')
            self.assertFalse(proof['shared_denial_exercised'])

    def test_jev_requires_expected_real_denial_and_original_outcome(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp);wire=synthetic_wire(root,'jev','bytes',2,70000);metrics=validate.replay_wire(root,wire)
            native=self.native('jev-ra','bytes',{'status':'blocked','reason':'original provider denial'})
            self.assertEqual(validate.classify_native(native,wire,metrics)['status'],'PASS_SHARED_GATE_DENIAL_OBSERVED')
            native['mode']='attempts';self.assertFalse(validate.classify_native(native,wire,metrics)['complete'])
            native['mode']='bytes';native['observed']['native_returned']=False
            self.assertFalse(validate.classify_native(native,wire,metrics)['complete'])

    def test_capture_all_four_cases_and_preserve_native_defaults(self):
        source=(HERE/'run_native.py').read_text();probe=(HERE/'probe.py').read_text();runner=(HERE/'run.sh').read_text()
        self.assertIn("for engine in ('decision-browser','jev-ra')",source);self.assertIn("for mode in ('attempts','bytes')",source)
        self.assertIn("tempfile.mkdtemp(prefix='jd.'",source);self.assertIn('assert len(case_records)==4',source)
        self.assertIn("JEV_RA_MAX_STEPS='24',JEV_RA_MAX_DECISIONS='12',JEV_RA_TIMEOUT_S='75'",probe)
        for unwanted in ('JEV_RA_AHEAD','JEV_RA_RETRY','--no-sandbox','present_admission'):self.assertNotIn(unwanted,probe)
        self.assertIn('native_status=$?',runner);self.assertIn('validation_status=$?',runner)
        self.assertIn('T19_DEADLINE_EVIDENCE_FINAL',(HERE/'seal_evidence.py').read_text())

    def test_missing_proof_remains_failed_and_evidence_is_retained(self):
        with tempfile.TemporaryDirectory() as temp,redirect_stdout(io.StringIO()):
            root=seal_evidence.initialize(Path(temp).resolve());self.assertEqual(root.name,'t19-deadline-linux-evidence')
            self.assertEqual(seal_evidence.seal(Path(temp),0),1)
            self.assertTrue((root/'SHA256SUMS').is_file())

    def test_whole_four_case_schema_preserves_distinct_cap_outcomes(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp);runs=[]
            for engine in ('decision-browser','jev-ra'):
                for mode in ('attempts','bytes'):
                    name=engine+'-'+mode;folder=root/'cases'/name;folder.mkdir(parents=True)
                    count=(12 if engine=='decision-browser' else 13) if mode=='attempts' else (1 if engine=='decision-browser' else 2)
                    wire=synthetic_wire(folder,'db' if engine=='decision-browser' else 'jev',mode,count,70000 if mode=='bytes' else None)
                    (folder/'independent-case.json').write_text(json.dumps(wire))
                    metrics=validate.replay_wire(folder,wire)
                    if engine=='decision-browser':
                        native_result={'pending_proposal':None,'result':{'terminal':'limit_exceeded','reason':'budget_limit',
                            'evidence':['budget:exhausted='+('provider_calls' if mode=='attempts' else 'input_bytes')],
                            'usage':{'calls':12 if mode=='attempts' else 2,'input_bytes':metrics['admitted_model_handler_bytes'],'steps':1}}}
                    else:native_result={'status':'blocked','reason':'original native provider denial'}
                    first='start_task' if engine=='decision-browser' else 'browser_open'
                    observed={'native_returned':True,'native_result':native_result,'wrapper_error':None,'original_start':0.0,
                        'native_outputs':[{'tool':first,'sent_monotonic_ns':1,'elapsed_seconds':0.0}],
                        'methods':[first],'registration_uninstalled':True,'viewport_configuration':{'JEV_RA_VIEWPORT':'900x557','scope':'mcp_child_only'}}
                    native={'engine':engine,'mode':mode,'native_attempts':1,'product_configured_limits':validate.LIMITS,'physical_dispatch_or_step_equivalence_proven':False,
                        'external_provider_calls':0,'paid_calls':0,'scored_t19_trials':0,'bootstrap_error':None,'observed':observed,
                        'profiles_remaining':[],'owned_processes_remaining':[],
                        'processes':[{'role':'chrome','command':validate.chrome_arguments('/tmp/owned/chrome',Path('/tmp/owned/c'))}]}
                    files={'native-case.json':native,'installed.json':{'installed_sha256':validate.BINARY_SHA,'launched_registered_command':True,'registration':{'args':['serve','--admission','task_scope']}},
                        'request.json':{'limits':validate.LIMITS,'mode':'isolated'},'browser-observation.json':{'processes':[{'executable_sha256':validate.CHROME_BINARY_SHA}],'cdp_version':{'Browser':'Chrome/160.0.8195.19'}},
                        'browser-version.json':{'Browser':'Chrome/160.0.8195.19'}}
                    for file,value in files.items():(folder/file).write_text(json.dumps(value))
                    runs.append({'name':name,'runtime':'/tmp/owned-'+name,'exit_code':0,'native_attempts':1})
            files={'native-host.json':{'system':'Linux','machine':'x86_64','ubuntu':'22.04','uid':1001,'github_job':validate.JOB,
                    'github_run_attempt':1,'source_commit':validate.SOURCE,'source_tree':validate.TREE},
                'chrome-input.json':{'download':{'sha256':validate.CHROME_ARCHIVE_SHA},'extracted':{'binary_sha256':validate.CHROME_BINARY_SHA},'sandbox_disabled':False},
                'dependency-verification.json':{'jev_ra_wheel_sha256':validate.WHEEL_SHA,'installed':{'jev-ra':{'version':'0.2.8'},'browser-harness':{'version':'0.1.13'}}},
                'case-runs.json':runs,'runtime-cleanup.json':{'remaining_owned_processes':[],'all_owned_roots_removed':True}}
            for file,value in files.items():(root/file).write_text(json.dumps(value))
            proof=validate.validate(root);self.assertTrue(proof['complete']);self.assertEqual(len(proof['cases']),4)
            self.assertEqual([case['classification']['shared_denial_exercised'] for case in proof['cases']],[False,False,True,True])
            self.assertFalse(proof['physical_dispatch_or_step_equivalence_proven'])


if __name__=='__main__':unittest.main()
