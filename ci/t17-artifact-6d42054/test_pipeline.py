"""No-browser/no-network supplementary native pipeline fixtures."""
import ast
import copy
import hashlib
import json
import os
from pathlib import Path
import shutil
import tarfile
import tempfile
import unittest
from unittest.mock import patch

import native
import run

OWN=Path(__file__).resolve().parent


def raw_fixture(output,installed,matrix,artifact=True):
    content=run.ARTIFACT_BYTES;filename='a'*64+'.bin'
    manifest={'type':'manifest','binary':str(installed),'binary_sha256':native.PRODUCT_SHA,'harness_sha256':native.MATRIX_SHA,
        'cases':['click'],'provider':'local','platform':'linux','architecture':'x86_64','attempts_per_case':1,
        'admission_mode':'task_scope','browser_mode':'isolated','synthetic_step_forms':False}
    row={'type':'case','run_id':'owned-supplement-mock-run','snapshot':{'result':{'run_id':'owned-supplement-mock-run',
        'terminal':'verified','functional':'verified','reason':None,'usage':{'steps':1,'calls':1},'artifact_ids':['owned-artifact']}},
        'start_task_calls':1,'startup_forms':0,'step_forms':0,'fixture_variant':'native_activation_form','confirmed':True,'oracle':True,
        'fixture_observation':{'success':True,'observed':[{'name':'activate','order':None,'query':None}]},
        'verification':{'page_checks':'verified','external_effect':'verified'},'usage_complete':True,'server_exited_cleanly':True,'error':None,
        'artifacts':[{'file':filename,'id':'owned-artifact','sha256':run.ARTIFACT_SHA,'bytes':19}]}
    rows=[manifest,row,{'type':'summary','confirmed':1,'calls_complete':True}]
    (output/'installed-browser.jsonl').write_text(''.join(json.dumps(value)+'\n' for value in rows))
    run.save(output/'installed-browser.command.json',{'command':[str(matrix),str(installed),native.PRODUCT_SHA,'local',str(output/'installed-browser.jsonl'),'click'],'code':0,'pid':123})
    run.save(output/'local-provider-decisions.json',[{'selected':'Click "Activate"','offered':{'a':'Click "Activate"'}}])
    run.save(output/'local-provider-errors.json',[])
    if artifact:(output/'artifacts'/filename).write_bytes(content)
    return rows,output/'artifacts'/filename


class Pipeline(unittest.TestCase):
    def test_exact_original_artifact_content_and_312_syntax(self):
        self.assertEqual(len(run.ARTIFACT_BYTES),19)
        self.assertEqual(hashlib.sha256(run.ARTIFACT_BYTES).hexdigest(),run.ARTIFACT_SHA)
        for file in OWN.glob('*.py'):ast.parse(file.read_text(),feature_version=(3,12))

    def test_real_native_archives_audit_only(self):
        inputs=Path(os.environ['T17_SUPPLEMENT_INPUTS'])
        manifest=json.loads((OWN/'inputs/candidate_manifest.json').read_bytes())
        assets=manifest['platforms']['linux_amd64']
        for archive_key,binary_key,bundle,leaf in [
            ('package','product','decision-browser-0.4.0-x86_64-unknown-linux-gnu','bin/decision-browser'),
            ('harness_archive','harness','decision-browser-product-matrix-6d42054a-x86_64-unknown-linux-gnu','bin/product_matrix')]:
            report=native.audit_archive(inputs/(bundle+'.tar.gz'),(bundle+'.tar.gz',assets[archive_key]['sha256'],bundle,leaf,assets[binary_key]['sha256']))
            self.assertEqual(report['target'],'x86_64-unknown-linux-gnu')

    def test_raw_original_bytes_are_required_not_hash_claim_only(self):
        with tempfile.TemporaryDirectory() as folder:
            output=Path(folder);(output/'artifacts').mkdir()
            rows,artifact=raw_fixture(output,Path('/owned/installed'),Path('/owned/matrix'),False)
            with self.assertRaises(AssertionError):run.verify_artifact(output,Path('/owned/installed'),Path('/owned/matrix'))
            artifact.write_bytes(run.ARTIFACT_BYTES)
            result=run.verify_artifact(output,Path('/owned/installed'),Path('/owned/matrix'))
            self.assertEqual(result['artifact']['checks_passed'],2)
            artifact.write_bytes(b'{"checks_passed":1}')
            with self.assertRaises(AssertionError):run.verify_artifact(output,Path('/owned/installed'),Path('/owned/matrix'))

    def test_historical_run_or_second_activation_is_rejected(self):
        with tempfile.TemporaryDirectory() as folder:
            output=Path(folder);(output/'artifacts').mkdir()
            rows,_=raw_fixture(output,Path('/owned/installed'),Path('/owned/matrix'))
            for mutation in ['historical','second']:
                changed=copy.deepcopy(rows)
                if mutation=='historical':
                    changed[1]['run_id']=changed[1]['snapshot']['result']['run_id']=run.HISTORICAL_RUN
                else:changed[1]['fixture_observation']['observed']*=2
                (output/'installed-browser.jsonl').write_text(''.join(json.dumps(value)+'\n' for value in changed))
                with self.assertRaises(AssertionError):run.verify_artifact(output,Path('/owned/installed'),Path('/owned/matrix'))

    def mocked_execute(self,missing_bytes=False):
        with tempfile.TemporaryDirectory() as folder:
            root=Path(folder).resolve();output=root/'evidence';output.mkdir();calls=[]
            binary_content=b'exact mock executable'
            expected=hashlib.sha256(binary_content).hexdigest()
            specs={key:(key+'.tgz','a'*64,key,'bin/decision-browser' if key=='candidate' else 'bin/product_matrix',expected) for key in ['candidate','matrix']}
            def extract(archive,destination,spec):
                target=destination/spec[2]/spec[3];target.parent.mkdir(parents=True);target.write_bytes(binary_content);return target
            def native_command(label,command,evidence,environment,cwd,**_kwargs):
                calls.append(label)
                self.assertTrue(Path(environment['HOME']).is_relative_to(output/'work'))
                self.assertNotIn('GH_TOKEN',environment)
                project=Path(command[command.index('--project')+1])
                if label=='install':
                    installed=project/'.decision-browser-install/native-runtimes/mock/decision-browser';installed.parent.mkdir(parents=True);installed.write_bytes(binary_content)
                    (project/'.codex/config.toml').write_text('model = "preserved-user-model"\n[mcp_servers.decision_browser]\ncommand = '+json.dumps(str(installed))+'\nargs = ["serve", "--admission", "task_scope"]\n')
                    (project/'.mcp.json').write_text(json.dumps({'mcpServers':{'other':{'command':'preserved-server'},'decision_browser':{'command':str(installed),'args':['serve','--admission','task_scope']}},'user':True}))
                else:
                    (project/'.codex/config.toml').write_text('model = "preserved-user-model"\n')
                    (project/'.mcp.json').write_text('{"mcpServers":{"other":{"command":"preserved-server"}},"user":true}\n')
                return b'{}'
            def browser(installed,matrix,chrome,evidence,cwd,environment):
                calls.append('installed-browser')
                raw_fixture(evidence,installed,matrix,not missing_bytes)
            with patch.object(run,'preflight',return_value=(specs,Path('/owned/chrome'))), \
                 patch.object(native,'extract',side_effect=extract),patch.object(native,'run',side_effect=native_command), \
                 patch.object(native,'browser_smoke',side_effect=browser),patch.object(native,'PRODUCT_SHA',expected),patch.object(native,'MATRIX_SHA',expected):
                if missing_bytes:
                    with self.assertRaises(AssertionError):run.execute(root,output,root/'inputs')
                else:
                    result=run.execute(root,output,root/'inputs')
                    self.assertEqual(result['status'],'PASS_SUPPLEMENTAL_INSTALLED_ARTIFACT_RETENTION')
                    self.assertTrue(result['owned_temp_cleanup']);self.assertFalse((output/'work').exists())
                self.assertEqual(calls,['install','installed-browser','uninstall'])
                self.assertTrue((output/'uninstall-verified.json').is_file())

    def test_one_install_registered_launch_uninstall_mock_pipeline(self):self.mocked_execute()
    def test_missing_bytes_still_uninstalls_and_never_replays(self):self.mocked_execute(True)

    def test_sealed_output_whitelist_and_private_members(self):
        with tempfile.TemporaryDirectory() as folder:
            root=Path(folder);output=root/'evidence';output.mkdir()
            run.save(output/'verification.json',{'status':'INCOMPLETE','raw_case_rows_present':False})
            run.seal(output)
            with tarfile.open(root/'t17-artifact-supplement.tar.gz') as archive:
                self.assertEqual({item.name for item in archive}, {'verification.json','evidence-map.json'})
                self.assertTrue(all(item.isfile() and item.mode==0o600 for item in archive.getmembers()))
        with tempfile.TemporaryDirectory() as folder:
            output=Path(folder);(output/'unexpected-sensitive-file').write_text('synthetic canary')
            with self.assertRaises(AssertionError):run.seal(output)

    def test_exact_first_push_and_declared_producer_paths(self):
        env={'GITHUB_REPOSITORY':'HaffASE/decision-browser','GITHUB_EVENT_NAME':'push','GITHUB_REF':run.BRANCH,'GITHUB_RUN_ATTEMPT':'1','GITHUB_SHA':'a'*40}
        event={'before':'0'*40,'after':'a'*40,'ref':run.BRANCH,'forced':False};run.trigger(env,event)
        with self.assertRaises(AssertionError):run.trigger(dict(env,GITHUB_RUN_ATTEMPT='2'),event)
        pins=json.loads((OWN/'payload-pins.json').read_bytes())
        exact={run.WORKFLOW,run.PREFIX+'/payload-pins.json',*(run.PREFIX+'/'+name for name in pins)}
        self.assertEqual(set(json.loads((OWN/'producer-paths.json').read_bytes())),exact)
        self.assertNotIn('src/browser.rs',exact)
        self.assertFalse(any(name.endswith(('.tar.gz','.zip')) for name in exact))
        for name,expected in pins.items():self.assertEqual(run.sha(OWN/name),expected)


if __name__=='__main__':unittest.main()
