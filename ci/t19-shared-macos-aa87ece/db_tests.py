"""DB-arm offline tests: no sockets, native execution, external calls or Git."""
from contextlib import redirect_stdout
import copy
import io
import json
from pathlib import Path
import re
import struct
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch

import db_probe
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
            entry=tarfile.TarInfo(support.BUNDLE+'/'+name);entry.mode=0o755 if name.startswith('bin/') else 0o644
            entry.size=len(data)
            if change=='escape' and name=='README.md':entry.name=support.BUNDLE+'/../escape'
            if change=='link' and name=='README.md':entry.type=tarfile.SYMTYPE;entry.linkname='/tmp/never-follow-unit';entry.size=0
            output.addfile(entry,io.BytesIO(data) if entry.isfile() else None)
    proof['archive_sha256']=support.file_sha(archive)
    proof_path=root/'build.json';proof_path.write_text(json.dumps(proof))
    return candidate,proof_path,proof,archive


def renderer():
    return {'url':'http://127.0.0.1:1/toy/','title':'Owned shared fixture','status':'Ready','visible':True,'readyState':'complete',
            'navigatorLanguage':'en-GB','navigatorLanguages':['en-GB','en'],'timezone':'UTC','intlLocale':'en-GB',
            'viewport':{'innerWidth':900,'innerHeight':557,'devicePixelRatio':1}}


class Tests(unittest.TestCase):
    def test_canonical_build_receipt_and_safe_extract(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp).resolve();candidate,proof_path,proof,archive=package(root)
            parsed,digest,selected=support.validate_build(candidate,proof_path)
            self.assertEqual(parsed,proof);self.assertEqual(digest,support.sha(proof_path.read_bytes()));self.assertEqual(selected,archive)
            destination=root/'extract';destination.mkdir()
            binary=support.extract_package(archive,destination,proof)
            self.assertEqual(support.file_sha(binary),proof['binary_sha256'])
            self.assertTrue(binary.is_relative_to(destination))

    def test_wrong_build_identity_or_smoke_is_rejected(self):
        for field,value in (('source_commit','0'*40),('source_tree','0'*40),('status','FAIL'),('smoke_pass',1),
                            ('archive_filename','../archive.tar.gz'),('binary_sha256','bad'),('archive_members',9)):
            with self.subTest(field=field),tempfile.TemporaryDirectory() as temp:
                root=Path(temp).resolve();candidate,proof_path,proof,_=package(root);proof[field]=value;proof_path.write_text(json.dumps(proof))
                with self.assertRaises(AssertionError):support.validate_build(candidate,proof_path)

    def test_bad_members_macho_or_inner_manifest_rejected(self):
        for change in ('escape','link','cpu','checksum','manifest'):
            with self.subTest(change=change),tempfile.TemporaryDirectory() as temp:
                root=Path(temp).resolve();_,_,proof,archive=package(root,change);destination=root/'extract';destination.mkdir()
                with self.assertRaises(AssertionError):support.extract_package(archive,destination,proof)
                self.assertFalse((root/'escape').exists())

    def test_archive_replacement_after_receipt_fails(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp).resolve();_,_,proof,archive=package(root);archive.write_bytes(b'changed')
            destination=root/'extract';destination.mkdir()
            with self.assertRaises(AssertionError):support.extract_package(archive,destination,proof)

    def test_complete_same_document_renderer(self):
        value=renderer();self.assertIs(support.valid_renderer(value,value['url']),value)
        for field,bad in (('status','Pending'),('title','wrong'),('visible',False),('navigatorLanguages',[]),('timezone',''),('intlLocale','')):
            with self.subTest(field=field):
                changed=copy.deepcopy(value);changed[field]=bad
                with self.assertRaises(AssertionError):support.valid_renderer(changed,value['url'])
        for key,bad in (('innerWidth',True),('innerHeight',0),('devicePixelRatio',float('nan'))):
            changed=copy.deepcopy(value);changed['viewport'][key]=bad
            with self.assertRaises(AssertionError):support.valid_renderer(changed,value['url'])

    def test_realm_exact_required_bindings_and_effective_fields(self):
        value=renderer();observer={'status':'OBSERVED_VISIBLE_READY_ON_OWNED_TARGET','snapshots':[value],
            'browser_version_raw':{'Browser':'Chrome/'+support.CHROME_VERSION},'chrome_executable_sha256':support.CHROME_SHA}
        bindings={'fixture_url':value['url'],'chrome_sha256':support.CHROME_SHA,'binary_sha256':'1'*64,'build_proof_sha256':'2'*64,
            'fixture_sha256':'3'*64,'start_task_calls':1}
        native={'result':{'terminal':'verified','functional':'verified'},'start_task_calls':1}
        with patch.dict('os.environ',{'GITHUB_RUN_ID':'123','GITHUB_JOB':support.JOB}):
            realm=db_probe.realm_from(native,observer,{'verified':True},bindings,[{'path':'/toy/'},{'path':'/favicon.ico'}],None)
        self.assertEqual(realm['status'],'PASS_NATIVE_REALM');self.assertEqual(realm['fixture_gets'],1)
        self.assertEqual(realm['chrome_version'],'160.0.8195.19');self.assertEqual(realm['binary_sha256'],'1'*64)
        self.assertEqual(realm['build_proof_sha256'],'2'*64);self.assertEqual(realm['fixture_sha256'],'3'*64)
        self.assertEqual(realm['viewport'],{'inner_width':900,'inner_height':557,'device_pixel_ratio':1})
        self.assertEqual(realm['navigator_languages'],['en-GB','en']);self.assertEqual(realm['timezone'],'UTC')
        self.assertEqual(realm['github_job'],support.JOB)

    def test_missing_witness_cleanup_or_hash_cannot_pass(self):
        value=renderer();native={'result':{'terminal':'verified','functional':'verified'},'start_task_calls':1}
        observer={'status':'OBSERVED_VISIBLE_READY_ON_OWNED_TARGET','snapshots':[value],
            'browser_version_raw':{'Browser':'Chrome/'+support.CHROME_VERSION},'chrome_executable_sha256':support.CHROME_SHA}
        bindings={'fixture_url':value['url'],'chrome_sha256':support.CHROME_SHA,'binary_sha256':'1'*64,'build_proof_sha256':'2'*64,'fixture_sha256':'3'*64,'start_task_calls':1}
        for change in ('witness','cleanup','proof','attempts','error'):
            current=copy.deepcopy(observer);data=copy.deepcopy(bindings);cleanup={'verified':True};error=None
            if change=='witness':current['snapshots']=[]
            elif change=='cleanup':cleanup['verified']=False
            elif change=='proof':data['build_proof_sha256']=None
            elif change=='attempts':data['start_task_calls']=2
            else:error={'type':'OriginalFailure'}
            self.assertEqual(db_probe.realm_from(native,current,cleanup,data,[{'path':'/toy/'}],error)['status'],'INCOMPLETE_NATIVE_REALM')

    def test_local_done_response_has_production_choice_type(self):
        url='http://127.0.0.1:1/toy/'
        payload={'model':support.MODEL,'state':{'goal':support.GOAL,'page':{'page':{'url':url,'text':'Ready'}}},
                 'questions':{'action':{'type':'choice','criteria':{'c0':'Wait','c1':'DONE — the requested goal is complete'}}}}
        result=support.done_response(payload,url)
        self.assertEqual(result['answers']['action']['type'],'choice');self.assertEqual(result['answers']['action']['choice'],'c1')
        self.assertEqual(result['answers']['action']['probabilities'],{'c0':0.0,'c1':1.0})
        payload['questions']['action']['criteria']['c1']='not DONE'
        with self.assertRaises(ValueError):support.done_response(payload,url)

    def test_mcp_host_request_is_retained_and_never_answered(self):
        class Process:
            stdout=io.StringIO('{"jsonrpc":"2.0","id":9,"method":"elicitation/create"}\n')
            stdin=io.StringIO()
        process=Process();mcp=Mcp(process);mcp.reader.join(timeout=1)
        with self.assertRaisesRegex(AssertionError,'unexpected_host_request_not_answered'):mcp.call('initialize',{})
        written=[json.loads(line) for line in process.stdin.getvalue().splitlines()]
        self.assertEqual(len(written),1);self.assertEqual(written[0]['method'],'initialize')
        self.assertTrue(any(row['direction']=='from_server' for row in mcp.messages))

    def test_one_start_real_project_installer_and_readonly_cdp(self):
        source=(HERE/'db_probe.py').read_text();observer=(HERE/'db_support.py').read_text()
        self.assertEqual(source.count("mcp.tool('start_task'"),1)
        self.assertIn("'install','codex','--project',project,'--admission','task_scope'",source)
        self.assertIn("'uninstall','codex','--project',project",source)
        self.assertNotIn('present_admission',source);self.assertNotIn('accept_admission',source)
        self.assertIn("'method':'Runtime.evaluate'",observer)
        for unsafe in ('Input.dispatch','Page.navigate','Emulation.','--no-sandbox','--ignore-certificate-errors'):
            self.assertNotIn(unsafe,source)

    def test_pinned_websocket_block_and_public_source_privacy(self):
        lock=(HERE/'db_websockets_requirements.txt').read_bytes()
        self.assertEqual(support.sha(lock),'a629e0ddcf2539639d544d75442454ec3e9f3c4f0d00d7a6707d76937498fcfa')
        self.assertEqual(lock.decode().splitlines()[0],'websockets==15.0.1 \\')
        for path in HERE.glob('db_*'):
            self.assertTrue(path.is_file());self.assertFalse(path.is_symlink())
            self.assertIsNone(re.search(rb'/(?:Users|home)/[A-Za-z0-9._-]+/',path.read_bytes()),path.name)

    def test_early_host_failure_retains_original_and_incomplete_realm(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp).resolve();evidence=root/'evidence'
            argv=['db_probe.py','--candidate',str(root/'candidate'),'--build-proof',str(root/'build.json'),
                  '--chrome',str(root/'chrome'),'--fixture',str(root/'fixture.html'),'--evidence',str(evidence)]
            with patch.object(sys,'argv',argv),patch.object(db_probe,'host_facts',side_effect=RuntimeError('owned offline host guard')),redirect_stdout(io.StringIO()):
                status=db_probe.main()
            self.assertEqual(status,1);realm=json.loads((evidence/'realm.json').read_bytes())
            self.assertEqual(realm['status'],'INCOMPLETE_NATIVE_REALM');self.assertFalse(realm['cleanup_verified'])
            error=json.loads((evidence/'db_original_error_before_cleanup.json').read_bytes())
            self.assertEqual(error['message'],'owned offline host guard');self.assertEqual(realm['native_attempts'],0)
            self.assertTrue((evidence/'db_started.json').is_file())


if __name__=='__main__':unittest.main()
