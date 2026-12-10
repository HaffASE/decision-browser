"""One installed-registration click supplement, separate from original T17."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tarfile

import fetch_t17
import native

SOURCE='6d42054adeec251d04a9828b1cc3003f1c12926d'
TREE='1298ab54495397bc5cd1f811dcdfa50e8ecb6bf7'
BRANCH='refs/heads/codex/t17-artifact-6d42054-20261210'
PREFIX='ci/t17-artifact-6d42054'
WORKFLOW='.github/workflows/t17-artifact-6d42054.yml'
MANIFEST_SHA='cb01c5af52f414de3008acef25cf96c806d3b9e8bed58867ec0a6a8a51d487f0'
FETCH_SHA='990a46af71599b028ac5af7bf5ae6a9ce0ad54e6da3df1a5f01531bed45dde4c'
HISTORICAL_RUN='run-18efdc3535bed946-1'
ARTIFACT_SHA='8cd756fc8359fb9bf875c8a687a6bef825573a8afe3e5a12ae1d5f8bad7371e1'
ARTIFACT_BYTES=b'{"checks_passed":2}'
FIXED_OUTPUTS={
 'preflight.json','host.json','original-t17.json','t17-inputs.json','archives.json',
 'registrations-before.json','registrations-installed.json','installed-runtime.json',
 'config-before-codex.toml','config-before-claude.json','config-installed-codex.toml','config-installed-claude.json',
 'install.command.json','install.stdout','install.stderr','installed-browser.command.json','installed-browser.stdout','installed-browser.stderr',
 'installed-browser.jsonl','local-provider-decisions.json','local-provider-errors.json',
 'uninstall.command.json','uninstall.stdout','uninstall.stderr','uninstall-verified.json','verification.json'}
sha=native.sha


def save(path,value):
    with path.open('x') as handle:json.dump(value,handle,indent=2);handle.write('\n')
    path.chmod(0o600)


def command(args,root):
    return subprocess.check_output(args,cwd=root,text=True).strip()


def trigger(env,event):
    assert env['GITHUB_REPOSITORY']=='HaffASE/decision-browser'
    assert env['GITHUB_EVENT_NAME']=='push' and env['GITHUB_REF']==BRANCH and env['GITHUB_RUN_ATTEMPT']=='1'
    assert event['before']=='0'*40 and event['after']==env['GITHUB_SHA'] and event['ref']==BRANCH and event['forced'] is False


def preflight(root,output,inputs):
    assert sys.platform=='linux' and platform.machine()=='x86_64' and sys.version_info[:2]==(3,12)
    release=dict(line.split('=',1) for line in Path('/etc/os-release').read_text().splitlines() if '=' in line)
    assert release['ID'].strip('"')=='ubuntu' and release['VERSION_ID'].strip('"')=='22.04'
    assert os.environ['RUNNER_OS']=='Linux' and os.environ['RUNNER_ARCH']=='X64' and os.environ['RUNNER_ENVIRONMENT']=='github-hosted'
    trigger(os.environ,json.loads(Path(os.environ['GITHUB_EVENT_PATH']).read_bytes()))
    assert all(not os.environ.get(key) for key in ['GH_TOKEN','GITHUB_TOKEN','OPENAI_API_KEY','TYPESAFE_API_KEY','OPENCODE_API_KEY','OPENROUTER_API_KEY','DECISION_BROWSER_PROVIDER'])
    ci=os.environ['GITHUB_SHA']
    assert command(['git','rev-list','--parents','-n','1',ci],root).split()==[ci,SOURCE]
    assert command(['git','rev-parse',SOURCE+'^{tree}'],root)==TREE
    own=root/PREFIX;pins=json.loads((own/'payload-pins.json').read_bytes())
    files={str(p.relative_to(own)) for p in own.rglob('*') if p.is_file() and p.name!='payload-pins.json'}
    assert files==set(pins)
    for name,expected in pins.items():assert not (own/name).is_symlink() and sha(own/name)==expected
    exact={WORKFLOW,PREFIX+'/payload-pins.json',*(PREFIX+'/'+name for name in pins)}
    declared=json.loads((own/'producer-paths.json').read_bytes())
    assert len(declared)==len(set(declared)) and set(declared)==exact
    assert set(command(['git','diff','--name-only',SOURCE,ci],root).splitlines())==exact
    command(['git','diff','--exit-code',ci,'--'],root)
    assert command(['git','ls-files','--others','--exclude-standard'],root)==''
    assert sha(own/'fetch_t17.py')==FETCH_SHA and sha(own/'inputs/candidate_manifest.json')==MANIFEST_SHA
    manifest=json.loads((own/'inputs/candidate_manifest.json').read_bytes())
    assert manifest['source_commit']==SOURCE and manifest['source_tree']==TREE
    assert manifest['original_candidate_manifest_sha256']=='336b80a1b3fd96af9b22141ea88e303c4fda545cd4051fa1b08afebb854f3d37'
    assert inputs.is_dir() and inputs.stat().st_uid==os.getuid() and inputs.stat().st_mode&0o077==0 and not inputs.is_relative_to(root)
    receipt=json.loads((inputs/'t17-inputs.json').read_bytes())
    assert receipt['status']=='VERIFIED_EXACT_T17_INPUTS' and receipt['github_run_id']==48518184685 and receipt['artifact_id']==16392381405
    assert receipt['official_zip_sha256']==fetch_t17.ZIP_SHA and receipt['official_zip_bytes']==38059372
    shutil.copyfile(inputs/'t17-inputs.json',output/'t17-inputs.json')
    save(output/'original-t17.json',{'github_run_id':48518184685,'artifact_id':16392381405,'official_zip_sha256':fetch_t17.ZIP_SHA,
        'runtime_gates':'all_nine_previously_passed','installed_run_id':HISTORICAL_RUN,'artifact_sha256':ARTIFACT_SHA,'artifact_bytes':19,
        'original_raw_artifact_retained':False,'historical_bytes_reconstructed':False,'supplement_is_distinct_run':True})
    chrome=Path('/usr/bin/google-chrome').resolve(strict=True)
    host=native.host_facts('GitHub-hosted Ubuntu22.04 Linux x86_64 VM on GitHub amd64 infrastructure',chrome)
    host['chrome_version']=command([str(chrome),'--version'],root)
    save(output/'host.json',host)
    specs={}
    assets=manifest['platforms']['linux_amd64']
    for kind,archive_key,binary_key,bundle,leaf in [
      ('candidate','package','product','decision-browser-0.4.0-x86_64-unknown-linux-gnu','bin/decision-browser'),
      ('matrix','harness_archive','harness','decision-browser-product-matrix-6d42054a-x86_64-unknown-linux-gnu','bin/product_matrix')]:
        specs[kind]=(bundle+'.tar.gz',assets[archive_key]['sha256'],bundle,leaf,assets[binary_key]['sha256'])
    reports={name:native.audit_archive(inputs/spec[0],spec) for name,spec in specs.items()}
    save(output/'archives.json',reports)
    save(output/'preflight.json',{'source_commit':SOURCE,'source_tree':TREE,'ci_commit':ci,'github_run_id':os.environ['GITHUB_RUN_ID'],
        'github_run_attempt':1,'candidate_manifest_sha256':manifest['original_candidate_manifest_sha256'],'transport_candidate_manifest_sha256':MANIFEST_SHA,
        'product_sha256':native.PRODUCT_SHA,'harness_sha256':native.MATRIX_SHA,'python':platform.python_version(),
        'image_os':os.environ.get('ImageOS'),'image_version':os.environ.get('ImageVersion'),'producer_paths':sorted(exact),
        'external_provider_calls':0,'paid_provider_calls':0,'scope':'one supplemental installed-registration activation; not full T17 rerun'})
    return specs,chrome


def retain_registration(project,output,label):
    save(output/('registrations-'+label+'.json'),native.snapshot(project))
    for suffix,name in [('codex.toml','.codex/config.toml'),('claude.json','.mcp.json')]:
        target=output/('config-'+('before' if label=='before' else 'installed')+'-'+suffix)
        with target.open('xb') as handle:handle.write((project/name).read_bytes())


def verify_artifact(output,installed,matrix):
    rows=[json.loads(line) for line in (output/'installed-browser.jsonl').read_text().splitlines()]
    assert len(rows)==3 and [row['type'] for row in rows]==['manifest','case','summary']
    manifest,case,summary=rows
    assert manifest['binary']==str(installed) and manifest['binary_sha256']==native.PRODUCT_SHA and manifest['harness_sha256']==native.MATRIX_SHA
    assert manifest['cases']==['click'] and manifest['provider']=='local' and manifest['platform']=='linux' and manifest['architecture']=='x86_64'
    assert manifest['attempts_per_case']==1 and manifest['admission_mode']=='task_scope' and manifest['browser_mode']=='isolated' and manifest['synthetic_step_forms'] is False
    record=json.loads((output/'installed-browser.command.json').read_bytes())
    assert record['command']==[str(matrix),str(installed),native.PRODUCT_SHA,'local',str(output/'installed-browser.jsonl'),'click'] and record['code']==0
    assert case['run_id']==case['snapshot']['result']['run_id'] and case['run_id']!=HISTORICAL_RUN
    assert case['start_task_calls']==1 and case['startup_forms']==case['step_forms']==0
    assert case['fixture_variant']=='native_activation_form' and case['confirmed'] is True and case['oracle'] is True
    assert case['fixture_observation']['success'] is True and case['fixture_observation']['observed']==[{'name':'activate','order':None,'query':None}]
    assert case['verification']=={'page_checks':'verified','external_effect':'verified'}
    task=case['snapshot']['result']
    assert task['terminal']==task['functional']=='verified' and task['reason'] is None
    assert task['usage']['steps']==task['usage']['calls']==1 and case['usage_complete'] and case['server_exited_cleanly'] and case['error'] is None
    assert summary['confirmed']==1 and summary['calls_complete']
    assert len(case['artifacts'])==1
    item=case['artifacts'][0]
    assert re.fullmatch(r'[0-9a-f]{64}\.bin',item['file']) and item['sha256']==ARTIFACT_SHA and item['bytes']==19
    assert task['artifact_ids']==[item['id']]
    path=output/'artifacts'/item['file']
    assert path.is_file() and not path.is_symlink() and path.stat().st_size==19 and sha(path)==ARTIFACT_SHA
    assert path.read_bytes()==ARTIFACT_BYTES and json.loads(path.read_bytes())=={'checks_passed':2}
    assert {file.name for file in (output/'artifacts').iterdir()}=={item['file']}
    decisions=json.loads((output/'local-provider-decisions.json').read_bytes())
    assert len(decisions)==1 and decisions[0]['selected']=='Click "Activate"'
    assert json.loads((output/'local-provider-errors.json').read_bytes())==[]
    return {'installed_run_id':case['run_id'],'raw_case_sha256':sha(output/'installed-browser.jsonl'),
        'artifact':{'file':'artifacts/'+item['file'],'sha256':sha(path),'bytes':path.stat().st_size,'checks_passed':2},
        'start_task_calls':1,'forms':0,'activate_events':1,'owned_loopback_decisions':1}


def execute(root,output,inputs):
    specs,chrome=preflight(root,output,inputs)
    work=output/'work';work.mkdir(mode=0o700)
    for name in ['home','xdg-config','xdg-cache','tmp','empty-path']:(work/name).mkdir(mode=0o700)
    environment={'HOME':str(work/'home'),'TMPDIR':str(work/'tmp'),'PATH':str(work/'empty-path'),'LANG':'C.UTF-8',
        'XDG_CONFIG_HOME':str(work/'xdg-config'),'XDG_CACHE_HOME':str(work/'xdg-cache'),
        'DECISION_BROWSER_PROVIDER':'local','DECISION_BROWSER_CHROME':str(chrome),
        'DECISION_BROWSER_CONFIG_FILE':str(work/'absent-provider.json')}
    binary=native.extract(inputs/specs['candidate'][0],work/'candidate',specs['candidate'])
    matrix=native.extract(inputs/specs['matrix'][0],work/'matrix',specs['matrix'])
    project=work/'clean project with spaces';native.seed_project(project)
    retain_registration(project,output,'before')
    (output/'artifacts').mkdir(mode=0o700)
    installed=None;attempted_install=False;sample=None
    try:
        attempted_install=True
        native.run('install',[binary,'install','both','--project',project,'--json'],output,environment,work)
        installed=native.registrations(project,native.PRODUCT_SHA,'task_scope')
        retain_registration(project,output,'installed')
        save(output/'installed-runtime.json',{'registered_path':str(installed),'registered_relative_path':str(installed.relative_to(project)),
            'sha256':sha(installed),'bytes':installed.stat().st_size,'admission':'task_scope','clients':['codex','claude'],
            'installed_from_archive_sha256':specs['candidate'][1],'source_commit':SOURCE})
        native.browser_smoke(installed,matrix,chrome,output,work,environment)
        sample=verify_artifact(output,installed,matrix)
    finally:
        if attempted_install:
            native.run('uninstall',[binary,'uninstall','both','--project',project,'--json'],output,environment,work)
            native.assert_uninstalled(project)
            save(output/'uninstall-verified.json',{'status':'PASS','both_registrations_removed':True,'unrelated_settings_preserved':True,
                'managed_skills_removed':True,'project_owned':True})
    assert sample is not None and not list((work/'tmp').iterdir())
    shutil.rmtree(work)
    result={'status':'PASS_SUPPLEMENTAL_INSTALLED_ARTIFACT_RETENTION','source_commit':SOURCE,'source_tree':TREE,
        'original_t17_run_id':48518184685,'original_installed_run_id':HISTORICAL_RUN,'historical_bytes_reconstructed':False,
        'installed_product_sha256':native.PRODUCT_SHA,'harness_sha256':native.MATRIX_SHA,
        'registration_verified':True,'uninstall_verified':True,'owned_temp_cleanup':True,'user_environment_untouched':True,
        'external_provider_calls':0,'paid_provider_calls':0,'full_lifecycle_repeated':False,**sample}
    return result


def seal(output):
    files={str(path.relative_to(output)):path for path in output.rglob('*') if path.is_file() and 'work' not in path.relative_to(output).parts}
    for name,path in files.items():
        assert not path.is_symlink() and (name in FIXED_OUTPUTS or re.fullmatch(r'artifacts/[0-9a-f]{64}\.bin',name)), 'unexpected_output_file'
    inventory={name:sha(path) for name,path in sorted(files.items())}
    save(output/'evidence-map.json',inventory)
    archive_path=output.parent/'t17-artifact-supplement.tar.gz'
    with tarfile.open(archive_path,'x:gz') as archive:
        for name in sorted(inventory)+['evidence-map.json']:
            path=output/name;info=archive.gettarinfo(str(path),arcname=name)
            assert info.isfile();info.mode=0o600;info.uid=info.gid=0;info.uname=info.gname=''
            with path.open('rb') as handle:archive.addfile(info,handle)
    archive_path.chmod(0o600)
    save(output.parent/'t17-artifact-archive.json',{'file':archive_path.name,'sha256':sha(archive_path),'bytes':archive_path.stat().st_size})


def main():
    os.umask(0o077)
    parser=argparse.ArgumentParser();parser.add_argument('--root',type=Path,required=True);parser.add_argument('--inputs',type=Path,required=True);parser.add_argument('--output',type=Path,required=True)
    args=parser.parse_args();output=args.output.resolve();output.mkdir(mode=0o700)
    code=1
    try:
        result=execute(args.root.resolve(strict=True),output,args.inputs.resolve(strict=True));code=0
    except Exception as error:
        result={'status':'INCOMPLETE','source_commit':SOURCE,'error_class':type(error).__name__,
            'raw_case_rows_present':(output/'installed-browser.jsonl').is_file(),'historical_bytes_reconstructed':False,
            'evidence_scope':'supplement only; retain available originals without inferring absent outcomes'}
    save(output/'verification.json',result)
    seal(output)
    return code


if __name__=='__main__':raise SystemExit(main())
