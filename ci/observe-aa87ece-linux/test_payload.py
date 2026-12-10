"""Offline provenance, process binding and archive checks; no browser/network."""
import ast
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch

OWN=Path(__file__).resolve().parent
PAYLOAD=OWN if (OWN/'run.py').is_file() else OWN/'payload/ci/observe-aa87ece-linux'
sys.path.insert(0,str(PAYLOAD))
import run
import launcher
import trial


class Payload(unittest.TestCase):
    def test_exact_observer_and_python310_syntax(self):
        self.assertEqual(run.sha(PAYLOAD/'passive.py'),run.HELPER_SHA)
        for path in PAYLOAD.glob('*.py'):
            ast.parse(path.read_text(),filename=path.name,feature_version=(3,10))

    def test_exact_both_native_archives_offline(self):
        manifest=json.loads((PAYLOAD/'inputs/candidate_manifest.json').read_bytes())
        self.assertEqual(run.sha(PAYLOAD/'inputs/candidate_manifest.json'),run.MANIFEST_SHA)
        assets=manifest['platforms']['linux_amd64']
        with tempfile.TemporaryDirectory() as folder:
            for archive_key,binary_key,bundle,binary_name,count in run.BUNDLES:
                binary=run.unpack(Path(os.environ['OBSERVER_T17_INPUTS'])/(bundle+'.tar.gz'),Path(folder),bundle,binary_name,count,
                                  assets[archive_key]['sha256'],assets[binary_key]['sha256'])
                self.assertEqual(run.sha(binary),assets[binary_key]['sha256'])

    def test_bad_digest_and_traversal_rejected_before_extract(self):
        with tempfile.TemporaryDirectory() as folder:
            root=Path(folder);archive=root/'bad.tgz'
            with tarfile.open(archive,'w:gz') as tar:
                entry=tarfile.TarInfo('root/../../escape');entry.size=1;tar.addfile(entry,io.BytesIO(b'x'))
            with self.assertRaises(AssertionError):
                run.unpack(archive,root,'root','bin/x',1,'0'*64,'0'*64)
            with self.assertRaises(AssertionError):
                run.unpack(archive,root,'root','bin/x',1,run.sha(archive),'0'*64)
            self.assertFalse((root/'root').exists())

    def test_exact_first_push_only(self):
        env={'GITHUB_REPOSITORY':'HaffASE/decision-browser','GITHUB_EVENT_NAME':'push',
             'GITHUB_REF':run.BRANCH,'GITHUB_RUN_ATTEMPT':'1','GITHUB_SHA':'c'*40}
        event={'before':'0'*40,'after':'c'*40,'ref':run.BRANCH,'forced':False}
        run.validate_trigger(env,event)
        for key,value in [('GITHUB_RUN_ATTEMPT','2'),('GITHUB_EVENT_NAME','pull_request'),('GITHUB_REF','refs/heads/main')]:
            with self.assertRaises(AssertionError):run.validate_trigger(dict(env,**{key:value}),event)
        with self.assertRaises(AssertionError):run.validate_trigger(env,dict(event,before='d'*40))

    def test_owned_proc_exact_path_hash_and_parent_binding(self):
        with tempfile.TemporaryDirectory() as folder:
            root=Path(folder);product=root/'product';harness=root/'harness';product.write_bytes(b'exactproduct');harness.write_bytes(b'exactharness')
            for pid,parent,path in [(123,122,product),(122,121,harness)]:
                proc=root/str(pid);proc.mkdir();(proc/'exe').symlink_to(path);(proc/'status').write_text('Name:\towned\nPPid:\t'+str(parent)+'\n')
            config={'product':str(product),'product_sha256':run.sha(product),'harness':str(harness),'harness_sha256':run.sha(harness),'tag':run.TAG}
            binding=launcher.bind(config,123,root)
            self.assertEqual((binding['product_pid'],binding['harness_pid'],binding['tag']),(123,122,run.TAG))
            with self.assertRaises(AssertionError):launcher.bind(dict(config,product_sha256='0'*64),123,root)
            with self.assertRaises(AssertionError):launcher.bind(dict(config,harness=str(product)),123,root)

    def test_adapter_one_unique_exact_action_no_substitution(self):
        state={'requests':0,'selections':0,'error':None}
        self.assertEqual(trial.select_action({'a':trial.PRODUCTS,'b':'Wait'},state),'a')
        with self.assertRaises(ValueError):trial.select_action({'a':trial.PRODUCTS},state)
        self.assertEqual(state['selections'],1)
        with self.assertRaises(ValueError):trial.select_action({'a':'Other'}, {'requests':0,'selections':0,'error':None})

    def test_seal_failure_retains_no_fabricated_attempt_and_private_members(self):
        with tempfile.TemporaryDirectory() as folder:
            root=Path(folder);output=root/'evidence';output.mkdir();run.save(output/'failure.json',{'status':'INCOMPLETE','raw_case_rows_present':False})
            run.seal(output)
            with tarfile.open(root/'linux-observer-evidence.tar.gz') as archive:
                members=archive.getmembers();self.assertEqual(sorted(item.name for item in members),['evidence-map.json','failure.json'])
                self.assertTrue(all(item.isfile() and item.mode == 0o600 for item in members))
            inventory=json.loads((output/'evidence-map.json').read_bytes())
            self.assertEqual(inventory,{'failure.json':run.sha(output/'failure.json')})

    def mock_execute(self, bad_count=False):
        with tempfile.TemporaryDirectory() as folder:
            root=Path(folder);output=root/'evidence';output.mkdir()
            def trial_once(index,product,harness,chrome,case,evidence):
                self.assertEqual(index,1)
                attempt=evidence/'attempt-1';attempt.mkdir()
                run.save(attempt/'command.json',{'pid':123})
                (attempt/'result.jsonl').write_bytes(b'original_mock_row\n')
                run.save(evidence/'process-binding.json',{'product_pid':124,'harness_pid':123,'tag':run.TAG,
                    'observer_exec_pid':125,'proc_exe_and_ppid_verified':True,'product_sha256':trial.PRODUCT_SHA,'harness_sha256':trial.HARNESS_SHA})
                observation={'run_local_provenance':{'public_run_tag':run.TAG,'owner_product_pid':124,'observer_pid':125},
                    'owned_transport_cleanup':{'chrome_child_exited':True,'relay_workers_exited':True},
                    'observed_script_sha256':run.OBSERVATION_SHA,'observation_complete':True,'status':'OBSERVED_SINGLE_PRODUCTS_INPUT',
                    'initial_exact_start_seen':True,'initial_unique_products_anchor_seen':True,
                    'products_geometry_matched_press':True,'products_geometry_matched_release':True,
                    'counts':{'mouse_move':1,'mouse_press':2 if bad_count else 1,'mouse_release':1,'mouse_press_acked':1,'mouse_release_acked':1,'other_input':0},
                    'parser_or_provenance_gaps':[],'decoder_error_codes':[],'owned_session_count':1,'handshakes_observed':1,
                    'trusted_dom_click_event_count':None,'external_effect':'unknown','raw_frames_saved':False,
                    'added_cdp_commands':0,'responses_modified_or_dropped':0}
                run.save(evidence/'input-observation.json',observation)
                return {'status':'verified','run_id':'owned-fixture-run','raw_sha256':'a'*64}
            with patch.object(run,'preflight',return_value=(PAYLOAD,root/'observation',root/'product',root/'harness',root/'chrome',{})), \
                 patch.object(trial,'run_trial',side_effect=trial_once) as trial_call, \
                 patch.object(run.verify_t18_observation,'verify',return_value={
                     'source_commit':run.SOURCE,'observer_sha256':run.HELPER_SHA,
                     'observation_complete':True,'exact_destination_observed':True,
                     'paid_run':False,'first_outcome':{'run_id':'owned-fixture-run'}}):
                if bad_count:
                    with self.assertRaises(AssertionError):run.execute(root,output)
                    self.assertFalse((output/'acceptance.json').exists())
                    self.assertTrue((output/'input-observation.json').is_file())
                else:
                    run.execute(root,output)
                    accepted=json.loads((output/'acceptance.json').read_bytes())
                    self.assertEqual(accepted['status'],'PASS_NATIVE_LINUX_OBSERVER_PUBLIC_SMOKE')
                    self.assertEqual(accepted['qualification'],'NOT_A_T18_SCORED_RESULT')
                self.assertEqual(trial_call.call_count,1)

    def test_full_receipt_pipeline_mocked(self):
        self.mock_execute()

    def test_bad_observer_count_preserves_first_row_and_never_retries(self):
        self.mock_execute(bad_count=True)

    def test_public_metadata_is_allowlisted_without_paths_or_tokens(self):
        candidate=json.loads((PAYLOAD/'inputs/candidate_manifest.json').read_bytes())
        host=json.loads((PAYLOAD/'inputs/host-receipt.json').read_bytes())
        self.assertEqual(set(candidate),{'format','source_commit','source_tree','status','original_candidate_manifest_sha256','platforms','native_t17'})
        self.assertEqual(set(host),{'format','source_commit','source_tree','runtime_verdict','github_run_id','artifact_id','official_zip_sha256','original_receipt_sha256','host','external_model_calls','paid_provider_calls'})
        self.assertEqual(set(host['host']),{'platform','arch','uname','dpkg','runner_os','runner_arch','runner_environment','os_id','os_version','image_os','image_version'})
        self.assertEqual(candidate['original_candidate_manifest_sha256'],run.ORIGINAL_MANIFEST_SHA)
        self.assertEqual(host['original_receipt_sha256'],run.ORIGINAL_T17_SHA)
        serialized=json.dumps([candidate,host])
        for value in ['/Users/','/home/','Bearer ','Authorization','GITHUB_TOKEN','api_key','environment_dump']:
            self.assertNotIn(value,serialized)

    def test_exact_declared_producer_set_excludes_product_source(self):
        pins=json.loads((PAYLOAD/'payload-pins.json').read_bytes())
        declared=json.loads((PAYLOAD/'producer-paths.json').read_bytes())
        run.validate_declared_paths(declared,pins,declared)
        with self.assertRaises(AssertionError):
            run.validate_declared_paths(declared+['src/browser.rs'],pins,declared+['src/browser.rs'])
        with self.assertRaises(AssertionError):
            run.validate_declared_paths(declared,pins,declared+['ci/client-aa87ece-linux/unexpected.py'])
        self.assertFalse(any(name.endswith('.tar.gz') for name in declared))
        for name,expected in pins.items():self.assertEqual(run.sha(PAYLOAD/name),expected)

    def test_no_multiattempt_sequence_or_paid_config_in_workflow(self):
        self.assertNotIn('def run_sequence',(PAYLOAD/'trial.py').read_text())
        self.assertEqual(run.WORKFLOW,'.github/workflows/verify-aa87ece-linux-keyless.yml')
        self.assertEqual(run.BRANCH,'refs/heads/codex/verify-aa87ece-linux-keyless-20261210')
        supplied=os.environ.get('OBSERVER_COMBINED_WORKFLOW')
        if supplied:
            workflow=Path(supplied).read_text()
            self.assertNotIn('secrets.',workflow)
            self.assertNotIn('environment:',workflow)
            self.assertIn('runs-on: ubuntu-22.04',workflow)
            self.assertIn('persist-credentials: false',workflow)
        self.assertNotIn('run_trial(2',(PAYLOAD/'run.py').read_text())


if __name__=='__main__':unittest.main()
