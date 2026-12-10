"""Hermetic DB-arm checks; fake processes only, no native/browser/socket/network."""
from contextlib import contextmanager,redirect_stdout
import io
import json
from pathlib import Path
import re
import struct
import sys
import tarfile
import tempfile
import time
import unittest
from unittest.mock import patch

import db_probe
import db_observer
from db_mcp import Mcp
import db_support as support

HERE=Path(__file__).resolve().parent


def package(root,change=None):
    candidate=root/'candidate';candidate.mkdir()
    binary=bytearray(32);binary[:4]=b'\xcf\xfa\xed\xfe';struct.pack_into('<I',binary,4,0x0100000c);struct.pack_into('<I',binary,12,2)
    if change=='cpu':struct.pack_into('<I',binary,4,0x01000007)
    binary=bytes(binary)
    manifest={'format':1,'version':'0.4.0','target':'aarch64-apple-darwin','platform':'darwin','arch':'arm64','file':'decision-browser','sha256':support.sha(binary)}
    proof={'status':'PASS','source_commit':support.SOURCE,'source_tree':support.TREE,'archive_filename':support.ARCHIVE,
        'archive_sha256':'pending','binary_sha256':support.sha(binary),'bundle_root':support.BUNDLE,'bundle_manifest':manifest,
        'smoke_pass':True,'archive_members':8,'private_paths_absent':True}
    content={'bin/decision-browser':binary,'LICENSE':b'owned unit','THIRD_PARTY_NOTICES.md':b'owned unit','README.md':b'owned unit',
        'manifest.json':json.dumps(manifest).encode(),'SHA256SUMS':(support.sha(binary)+'  bin/decision-browser\n').encode()}
    if change=='checksum':content['SHA256SUMS']=b'wrong\n'
    if change=='manifest':content['manifest.json']=b'{}'
    archive=candidate/support.ARCHIVE
    with tarfile.open(archive,'w:gz') as output:
        for name in (support.BUNDLE,support.BUNDLE+'/bin'):
            entry=tarfile.TarInfo(name);entry.type=tarfile.DIRTYPE;entry.mode=0o755;output.addfile(entry)
        for name,data in content.items():
            entry=tarfile.TarInfo(support.BUNDLE+'/'+name);entry.mode=0o755 if name.startswith('bin/') else 0o644;entry.size=len(data)
            if change=='escape' and name=='README.md':entry.name=support.BUNDLE+'/../escape'
            if change=='link' and name=='README.md':entry.type=tarfile.SYMTYPE;entry.linkname='/tmp/never-follow-unit';entry.size=0
            output.addfile(entry,io.BytesIO(data) if entry.isfile() else None)
    proof['archive_sha256']=support.file_sha(archive);proof_path=root/'build.json';proof_path.write_text(json.dumps(proof))
    return candidate,proof_path,proof,archive


class Tests(unittest.TestCase):
    def test_build_and_safe_exact_arm64_extract(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp).resolve();candidate,path,proof,archive=package(root)
            parsed,digest,selected=support.validate_build(candidate,path)
            self.assertEqual(parsed,proof);self.assertEqual(digest,support.file_sha(path));self.assertEqual(selected,archive)
            destination=root/'extract';destination.mkdir();binary=support.extract_package(archive,destination,proof)
            self.assertEqual(support.file_sha(binary),proof['binary_sha256'])

    def test_wrong_build_identity_smoke_or_pins_rejected(self):
        for field,value in (('source_commit','0'*40),('source_tree','0'*40),('status','FAIL'),('smoke_pass',1),
                            ('archive_filename','../archive.tar.gz'),('binary_sha256','bad'),('archive_members',9)):
            with self.subTest(field=field),tempfile.TemporaryDirectory() as temp:
                root=Path(temp).resolve();candidate,path,proof,_=package(root);proof[field]=value;path.write_text(json.dumps(proof))
                with self.assertRaises(AssertionError):support.validate_build(candidate,path)

    def test_unsafe_members_and_wrong_binary_rejected(self):
        for change in ('escape','link','cpu','checksum','manifest'):
            with self.subTest(change=change),tempfile.TemporaryDirectory() as temp:
                root=Path(temp).resolve();_,_,proof,archive=package(root,change);destination=root/'extract';destination.mkdir()
                with self.assertRaises(AssertionError):support.extract_package(archive,destination,proof)
                self.assertFalse((root/'escape').exists())

    def test_replaced_archive_rejected(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp).resolve();_,_,proof,archive=package(root);archive.write_bytes(b'changed');destination=root/'extract';destination.mkdir()
            with self.assertRaises(AssertionError):support.extract_package(archive,destination,proof)

    def test_exact_profile_and_ancestry(self):
        chrome=Path('/owned/Google Chrome for Testing');profile=Path('/tmp/unit/t/decision-browser-rust-cdp-1')
        line=str(chrome)+' --headless=new --user-data-dir='+str(profile)
        rows=db_observer.parse_process_table('100 1 owned-mcp\n101 100 '+line+'\n102 999 '+line+'\n103 100 '+line+'-suffix\n104 100 '+str(chrome)+'evil --user-data-dir='+str(profile))
        found=db_observer.exact_browser_rows(rows,100,profile,chrome)
        self.assertEqual([row['pid'] for row in found],[101]);self.assertEqual(found[0]['ancestor_mcp_pid'],100)
        self.assertEqual(found[0]['arguments'][0],str(chrome));self.assertEqual(found[0]['ppid'],100)
        self.assertEqual(db_observer.exact_browser_rows(rows,777,profile,chrome),[])

    def test_unsafe_owned_chrome_flags_rejected(self):
        for flag in ('--no-sandbox','--disable-setuid-sandbox'):
            rows=[{'pid':2,'ppid':1,'command':'/owned/chrome --user-data-dir=/tmp/unit '+flag}]
            with self.assertRaises(AssertionError):db_observer.exact_browser_rows(rows,1,Path('/tmp/unit'),Path('/owned/chrome'))

    def test_renderer_flat_normalization_is_observed(self):
        value={'url':'http://127.0.0.1:9/start','status':'Pending','readyState':'complete',
               'viewport':{'innerWidth':900,'innerHeight':557,'devicePixelRatio':2},
               'timezone':'UTC','navigatorLanguage':'en-GB','navigatorLanguages':['en-GB','en'],'intlLocale':'en-GB'}
        result={};db_observer.apply_renderer(result,value,('http','127.0.0.1',9))
        self.assertEqual(result['viewport'],{'inner_width':900,'inner_height':557,'device_pixel_ratio':2})
        self.assertEqual(result['navigator_languages'],['en-GB','en']);self.assertEqual(result['timezone'],'UTC')
        self.assertIsNone(result['renderer_limit']);self.assertEqual(result['target_url'],value['url'])
        for bad in ('http://127.0.0.1:10/start','https://example.test/'):
            with self.assertRaises(AssertionError):db_observer.apply_renderer({},dict(value,url=bad),('http','127.0.0.1',9))
        with self.assertRaises(AssertionError):db_observer.apply_renderer({},dict(value,readyState='loading'),('http','127.0.0.1',9))

    def test_private_environment_does_not_forward_credentials(self):
        with tempfile.TemporaryDirectory() as temp,patch.dict('os.environ',{'GH_TOKEN':'unit','GITHUB_TOKEN':'unit','OPENAI_API_KEY':'unit'},clear=True):
            env=db_probe.scoped_environment(Path(temp),Path('/owned/chrome'))
            self.assertEqual(env['TZ'],'UTC');self.assertNotIn('GH_TOKEN',env);self.assertNotIn('GITHUB_TOKEN',env);self.assertNotIn('OPENAI_API_KEY',env)
            self.assertEqual(env['DECISION_BROWSER_CHROME'],'/owned/chrome');self.assertTrue(Path(env['HOME']).is_dir())

    def test_owned_context_has_decorator_and_only_owned_pid(self):
        class Process:
            pid=441;stdin=io.StringIO();returncode=None
            def poll(self):return self.returncode
            def wait(self,timeout):self.returncode=0;return 0
        process=Process();records=[]
        with tempfile.TemporaryDirectory() as temp,patch.object(db_probe.subprocess,'Popen',return_value=process) as popen,patch.object(db_probe.os,'killpg') as kill:
            with db_probe.owned(['/owned/mcp'],'mcp',{'HOME':'/owned/home'},Path(temp),Path(temp),records,stdio=True) as actual:self.assertIs(actual,process)
            kill.assert_not_called();self.assertEqual(records[0]['pid'],441);self.assertEqual(records[0]['exit_code'],0)
            self.assertEqual(popen.call_args.kwargs['env'],{'HOME':'/owned/home'})
            self.assertTrue(popen.call_args.kwargs['start_new_session'])

    def test_owned_abrupt_exit_signals_exact_group_only(self):
        class Process:
            pid=442;stdin=None;returncode=None
            def poll(self):return self.returncode
            def wait(self,timeout):self.returncode=-15;return -15
        records=[]
        with tempfile.TemporaryDirectory() as temp,patch.object(db_probe.subprocess,'Popen',return_value=Process()),patch.object(db_probe.os,'killpg') as kill:
            with db_probe.owned(['/owned/mcp'],'mcp',{},Path(temp),Path(temp),records):pass
            kill.assert_called_once_with(442,db_probe.signal.SIGTERM)
            self.assertEqual(records[0]['cleanup_signals'],['SIGTERM_owned_process_group'])

    def test_original_wire_start_not_reset_and_raw_output_retained(self):
        class Client:
            def call(self,*args):return {'structuredContent':{'original':'observed'}}
        with patch.object(db_probe.time,'monotonic',return_value=123.25):
            window=db_probe.OriginalWindow(120.0);self.assertEqual(window.elapsed(),3.25);self.assertEqual(window.remaining(),71.75)
            client=Client();result=db_probe.raw_tool(client,window,'start_task',{'request':{}})
            self.assertEqual(client.native_outputs[0]['original_response'],result)
            self.assertEqual(client.native_outputs[0]['elapsed_seconds'],3.25);self.assertTrue(client.native_outputs[0]['accepted_before_cutoff'])

    def test_wall_late_output_retained_before_rejection(self):
        class Deadline:
            def require_open(self,stage):
                if stage.startswith('after_'):raise TimeoutError('original cutoff')
            def remaining(self):return 1
            def elapsed(self):return 74
        class Client:
            def tool(self,*args):return {'original':'late'}
        client=Client()
        with self.assertRaises(TimeoutError):db_probe.bounded_tool(client,Deadline(),'get_task',{})
        self.assertEqual(client.dispatch[0]['rejected_output_after_cutoff'],{'original':'late'})
        self.assertEqual(client.dispatch[0]['error_type'],'TimeoutError')

    def test_host_requests_never_answered(self):
        class Process:
            stdout=io.StringIO('{"jsonrpc":"2.0","id":9,"method":"elicitation/create"}\n');stdin=io.StringIO()
        process=Process();mcp=Mcp(process);mcp.reader.join(timeout=1)
        with self.assertRaisesRegex(AssertionError,'unexpected_host_request_not_answered'):mcp.call('initialize',{})
        written=[json.loads(line) for line in process.stdin.getvalue().splitlines()]
        self.assertEqual(len(written),1);self.assertEqual(written[0]['method'],'initialize');self.assertEqual(mcp.methods,['initialize'])
        self.assertEqual(mcp.received[0]['method'],'elicitation/create')

    def test_host_preflight_failure_is_retained_without_native_start(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp).resolve();evidence=root/'evidence'
            argv=['db_probe.py','--candidate',str(root/'candidate'),'--build-proof',str(root/'build.json'),
                  '--chrome',str(root/'chrome'),'--case','attempts','--evidence',str(evidence)]
            with patch.object(sys,'argv',argv),patch.object(db_probe,'host_facts',side_effect=RuntimeError('offline host guard')),redirect_stdout(io.StringIO()):
                status=db_probe.main()
            self.assertEqual(status,1);native=json.loads((evidence/'native-case.json').read_bytes())
            self.assertEqual(native['native_attempts'],0);self.assertIsNone(native['observed'])
            self.assertEqual(native['bootstrap_error']['message'],'offline host guard')
            self.assertTrue((evidence/'db_started.json').is_file());self.assertFalse(native['cleanup']['scratch_removed'])

    def test_fake_installed_wire_flow_keeps_original_terminal_and_uninstalls(self):
        with tempfile.TemporaryDirectory() as temp:
            runtime=Path(temp).resolve();evidence=runtime/'evidence';evidence.mkdir()
            installed=runtime/'installed';installed.write_bytes(b'unit-only installed binary')
            proof={'binary_sha256':support.file_sha(installed),'archive_sha256':'1'*64}
            case=type('Case',(),{'model':'owned-model','goal':'owned goal','fixture_url':'http://127.0.0.1:9/start',
                'provider_url':'http://127.0.0.1:9/v1/systemone','base_url':'http://127.0.0.1:9',
                'starts':0})()
            def start():case.starts+=1;return time.monotonic()
            case.start=start
            queued={'result':{'run_id':'original-run','terminal':'running','timings':{}},'pending_proposal':None}
            terminal={'result':{'run_id':'original-run','terminal':'limit_exceeded','functional':'budget_limit',
                'timings':{'total':1},'usage':{'calls':12,'steps':4,'input_bytes':100}},'pending_proposal':None}
            class Client:
                def __init__(self,process):self.methods=[];self.received=[];self.messages=[]
                def send(self,**kwargs):pass
                def call(self,name,args,timeout=10):
                    self.methods.append(name if name!='tools/call' else args['name'])
                    if name=='initialize':return {'serverInfo':{'name':'decision-browser','version':'0.4.0'}}
                    if name=='tools/list':return {'tools':[]}
                    if name=='tools/call':
                        self.received.append({'id':len(self.methods),'result':args})
                        if args['name']=='start_task':
                            assert case.starts==1
                            assert args['arguments']['request']['limits']==support.LIMITS
                        return {'structuredContent':queued if args['name']=='start_task' else terminal}
                    raise AssertionError(name)
                def tool(self,name,args,timeout=10):
                    self.methods.append(name)
                    assert name=='capabilities'
                    return {'provider':'local','provider_ready':True,'admission_mode':'task_scope','api_key_present':False}
            @contextmanager
            def owned(args,role,env,root,output,records,stdio=False):
                record={'role':role,'pid':441,'command':list(map(str,args)),'environment_keys':sorted(env)}
                records.append(record)
                yield type('Process',(),{'pid':441})()
                record.update(exit_code=0,cleanup_signals=[])
            def command(label,args,environment,cwd,output):
                path=runtime/'project/.codex/config.toml'
                if label=='install':path.write_text('project_doc_max_bytes = 65536\n[mcp_servers.decision_browser]\ncommand = '+json.dumps(str(installed))+'\nargs = ["serve", "--admission", "task_scope"]\n')
                else:path.write_text('project_doc_max_bytes = 65536\n')
            def observer(root,chrome,pid,stop,value):
                assert pid==441
                value.update(profile=str(runtime/'t/profile'),processes=[{'pid':442,'executable_sha256':support.CHROME_SHA}],
                             cdp_version={'Browser':'Chrome/'+support.CHROME_VERSION})
            environment={'DECISION_BROWSER_CHROME':'/owned/chrome'};processes=[]
            with patch.object(db_probe,'command',side_effect=command),patch.object(db_probe,'owned',owned),patch.object(db_probe,'Mcp',Client),patch.object(db_probe,'observe',side_effect=observer):
                result=db_probe.run_wire(case,runtime/'bootstrap',runtime,evidence,environment,processes,proof,'2'*64)
            self.assertTrue(result['native_returned']);self.assertEqual(result['native_result'],terminal)
            self.assertEqual(result['methods'].count('start_task'),1);self.assertEqual(case.starts,1)
            self.assertIsNone(result['wrapper_error']);self.assertTrue(result['registration_uninstalled'])
            actual=json.loads((evidence/'installed.json').read_bytes())
            self.assertEqual(actual['installed_sha256'],proof['binary_sha256']);self.assertEqual(actual['build_proof_sha256'],'2'*64)
            self.assertEqual(json.loads((evidence/'original-native-terminal.json').read_bytes()),terminal)
            self.assertEqual(json.loads((evidence/'native-outputs.json').read_bytes())[0]['original_response'],{'structuredContent':queued})
            self.assertEqual(processes[0]['exit_code'],0)

    def test_exact_host_ref_quotas_and_public_privacy(self):
        self.assertEqual(support.REF,'refs/heads/codex/t19-macos-limits-aa87ece-keyless-20261210')
        self.assertEqual(support.LIMITS,{'max_steps':24,'max_provider_calls':12,'max_seconds':75,'max_input_bytes':131072})
        source=(HERE/'db_probe.py').read_text();observer=(HERE/'db_observer.py').read_text()
        self.assertEqual(source.count("'start_task',{'request':request}"),2)
        self.assertIn("'install','codex','--project',project,'--admission','task_scope'",source)
        self.assertIn("'uninstall','codex','--project',project",source)
        self.assertNotIn('accept_admission',source);self.assertIn("'method':'Runtime.evaluate'",observer)
        self.assertEqual(support.sha((HERE/'db_websockets_requirements.txt').read_bytes()),'a629e0ddcf2539639d544d75442454ec3e9f3c4f0d00d7a6707d76937498fcfa')
        for path in HERE.glob('db_*'):
            self.assertTrue(path.is_file());self.assertFalse(path.is_symlink())
            self.assertIsNone(re.search(rb'/(?:Users|home)/[A-Za-z0-9._-]+/',path.read_bytes()),path.name)
        for forbidden in ('Input.dispatch','Page.navigate','Emulation.','--ignore-certificate-errors'):
            self.assertNotIn(forbidden,observer);self.assertNotIn(forbidden,source)


if __name__=='__main__':unittest.main()
