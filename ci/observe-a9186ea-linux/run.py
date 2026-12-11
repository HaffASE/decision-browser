"""Inert until explicitly run: one exact Linux keyless Products observer trial."""
import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import platform
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time

import trial
import verify_t18_observation

SOURCE = 'a9186eacd030a05df1454b109f681ff46ef59059'
TREE = '539667a1988382c7eca5328990063c5ec288cd3f'
PREFIX = 'ci/observe-a9186ea-linux'
BRANCH = 'refs/heads/codex/observe-a9186ea-linux-keyless-20261211'
WORKFLOW = '.github/workflows/observe-a9186ea-linux-keyless.yml'
MANIFEST_SHA = '22e2054d9848640a75626dcc190cbec22e4dce8e8dc9421c098245e6c2e84780'
ORIGINAL_MANIFEST_SHA = '6860263ae7da4879c50a78447e9d3b702e7123a80bb17562a529a1d43c2f42de'
T17_SHA = '52031bb2f2840dd3685bafb62234716926da1389fe38ea8a973b30453ecd3530'
ORIGINAL_T17_SHA = 'fce37ffa5dedcf680142ea8e8fdf118c8b80a6f9b42708ffb71681d444428f26'
HELPER_SHA = '11855ff5483e1881d6272dc5af34692d6d7a424a36ee6eb151c3ee38edb37460'
OBSERVATION_SHA = 'd595bac289de334a0bcc55bc55e834b7fe17a9d2afee68139fa83b1d3991e807'
TAG = 'products-a9186ea-linux-keyless-original'
BUNDLES = [
 ('package','product','decision-browser-0.4.0-x86_64-unknown-linux-gnu', 'bin/decision-browser',8),
 ('harness_archive','harness','decision-browser-product-matrix-a9186eac-x86_64-unknown-linux-gnu','bin/product_matrix',5)]
KEYS = ('OPENAI_API_KEY','TYPESAFE_API_KEY','OPENCODE_API_KEY','OPENROUTER_API_KEY','DECISION_BROWSER_PROVIDER','GH_TOKEN','GITHUB_TOKEN')
sha = trial.sha
save = trial.save


def command(args, root):
    return subprocess.check_output(args, cwd=root, text=True).strip()


def validate_trigger(env, event):
    assert env['GITHUB_REPOSITORY'] == 'HaffASE/decision-browser'
    assert env['GITHUB_EVENT_NAME'] == 'push' and env['GITHUB_REF'] == BRANCH and env['GITHUB_RUN_ATTEMPT'] == '1'
    assert event['before'] == '0'*40 and event['after'] == env['GITHUB_SHA']
    assert event['ref'] == BRANCH and event['forced'] is False


def validate_declared_paths(declared, pins, paths):
    own = {PREFIX + '/payload-pins.json', *(PREFIX + '/' + name for name in pins)}
    assert isinstance(declared, list) and all(isinstance(name, str) for name in declared)
    assert len(declared) == len(set(declared))
    assert set(declared) == own | {WORKFLOW}, 'observer_only_transport_required'
    for name in declared:
        path = PurePosixPath(name)
        assert path.parts and not path.is_absolute() and '..' not in path.parts and '\\' not in name
        assert name in own or name == WORKFLOW
    assert {name for name in declared if name.startswith(PREFIX + '/')} == own
    assert set(paths) == set(declared), 'unreviewed_source_overlay_path'


def unpack(archive, output, root_name, binary_name, count, archive_sha, binary_sha):
    assert sha(archive) == archive_sha
    with tarfile.open(archive, 'r:gz') as tar:
        members=tar.getmembers()
        assert len(members) == count and len({item.name for item in members}) == count
        assert sum(item.size for item in members) <= 16*1024*1024
        for item in members:
            path=PurePosixPath(item.name)
            assert path.parts and not path.is_absolute() and '..' not in path.parts and path.parts[0] == root_name
            assert all(not part.startswith('._') for part in path.parts)
            assert (item.isfile() or item.isdir()) and item.mode & 0o7000 == 0
        # Paths, member types, unique names and total size validated before extraction.
        tar.extractall(output)
    binary=output/root_name/binary_name
    assert sha(binary) == binary_sha and os.access(binary, os.X_OK)
    with binary.open('rb') as handle:
        header=handle.read(20)
    assert header[:5] == b'\x7fELF\x02' and header[5] == 1 and header[18:20] == b'\x3e\x00'
    metadata=json.loads((output/root_name/'manifest.json').read_bytes())
    assert metadata['target'] == 'x86_64-unknown-linux-gnu'
    assert metadata['sha256'] == binary_sha
    return binary


def preflight(root, output):
    assert sys.platform == 'linux' and platform.machine() == 'x86_64'
    assert sys.version_info >= (3,10)
    release=dict(line.split('=',1) for line in Path('/etc/os-release').read_text().splitlines() if '=' in line)
    assert release['ID'].strip('"') == 'ubuntu' and release['VERSION_ID'].strip('"') == '22.04'
    assert os.environ['RUNNER_OS'] == 'Linux' and os.environ['RUNNER_ARCH'] == 'X64'
    assert os.environ['RUNNER_ENVIRONMENT'] == 'github-hosted'
    validate_trigger(os.environ,json.loads(Path(os.environ['GITHUB_EVENT_PATH']).read_bytes()))
    assert all(not os.environ.get(key) for key in KEYS), 'provider_environment_present'
    ci=os.environ['GITHUB_SHA']
    assert command(['git','rev-list','--parents','-n','1',ci],root).split() == [ci,SOURCE]
    assert command(['git','rev-parse',SOURCE+'^{tree}'],root) == TREE
    changes=command(['git','diff','--name-status','--no-renames','-z',SOURCE,ci],root).split('\0')
    assert changes[-1] == ''
    changes=changes[:-1]
    assert changes[::2] == ['A'] * (len(changes)//2), 'transport_must_only_add_files'
    paths=changes[1::2]
    command(['git','diff','--exit-code',ci,'--'],root)
    own=root/PREFIX
    pins=json.loads((own/'payload-pins.json').read_bytes())
    actual=sorted(str(path.relative_to(own)) for path in own.rglob('*') if path.is_file() and path.name != 'payload-pins.json')
    assert actual == sorted(pins)
    declared=json.loads((own/'producer-paths.json').read_bytes())
    validate_declared_paths(declared, pins, paths)
    assert command(['git','ls-files','--others','--exclude-standard'],root)=='', 'untracked_checkout_file'
    for name,expected in pins.items():
        path=own/name
        assert path.is_file() and not path.is_symlink() and sha(path) == expected
    assert sha(own/'passive.py') == HELPER_SHA
    assert sha(own/'inputs/candidate_manifest.json') == MANIFEST_SHA
    manifest=json.loads((own/'inputs/candidate_manifest.json').read_bytes())
    assert manifest['source_commit'] == SOURCE and manifest['source_tree'] == TREE
    assert manifest['status'] == 'T17_NATIVE_LIFECYCLE_PASSED_LINUX'
    assert manifest['original_candidate_manifest_sha256']==ORIGINAL_MANIFEST_SHA
    assert sha(own/'inputs/host-receipt.json') == T17_SHA
    t17=json.loads((own/'inputs/host-receipt.json').read_bytes())
    assert t17['runtime_verdict'] == 'PASS' and t17['github_run_id'] == 48832389775
    assert t17['github_job_id'] == 150149978478
    assert t17['artifact_id'] == 16550731160 and t17['original_receipt_sha256']==ORIGINAL_T17_SHA
    assert t17['official_zip_sha256'] == 'd9fb1fb4f6d9e84408438500778d327f8c48ce973c1c51c84e48139e469a52e6'
    inputs=Path(os.environ['OBSERVER_T17_INPUTS']).resolve(strict=True)
    assert inputs.is_dir() and inputs.stat().st_uid==os.getuid() and inputs.stat().st_mode & 0o077==0
    assert not inputs.is_relative_to(root)
    input_receipt=json.loads((inputs/'t17-inputs.json').read_bytes())
    assert input_receipt['status']=='VERIFIED_EXACT_T17_INPUTS' and input_receipt['github_run_id']==48832389775
    assert input_receipt['github_job_id']==150149978478
    assert input_receipt['artifact_id']==16550731160 and input_receipt['official_zip_sha256']==t17['official_zip_sha256']
    assert input_receipt['official_zip_bytes']==38308402 and input_receipt['authorization_or_redirect_data_saved'] is False
    shutil.copyfile(inputs/'t17-inputs.json',output/'t17-inputs.json')
    assets=manifest['platforms']['linux_amd64'];unpacked=output/'unpacked';unpacked.mkdir(mode=0o700)
    binaries=[]
    for archive_key,binary_key,bundle,binary_name,count in BUNDLES:
        archive=inputs/(bundle+'.tar.gz')
        binaries.append(unpack(archive,unpacked,bundle,binary_name,count,assets[archive_key]['sha256'],assets[binary_key]['sha256']))
    source=root/'assets/matrix_observation.js'
    assert sha(source) == OBSERVATION_SHA
    cases=json.loads((root/'fixtures/cases.json').read_bytes())['cases']
    assert json.loads(command([str(binaries[1]),'--list'],root)) == [case['name'] for case in cases]
    chrome=Path('/usr/bin/google-chrome')
    assert chrome.is_file() and os.access(chrome,os.X_OK)
    save(output/'preflight.json',{'source_commit':SOURCE,'source_tree':TREE,'ci_commit':ci,
        'github_run_id':os.environ['GITHUB_RUN_ID'],'run_attempt':1,'tag':TAG,
        'host':{'system':platform.system(),'architecture':platform.machine(),'ubuntu':'22.04',
                'python':platform.python_version(),'runner_environment':os.environ['RUNNER_ENVIRONMENT'],
                'image_os':os.environ.get('ImageOS'),'image_version':os.environ.get('ImageVersion')},
        'chrome_version':command([str(chrome),'--version'],root),'candidate_manifest_sha256':ORIGINAL_MANIFEST_SHA,'transport_candidate_manifest_sha256':MANIFEST_SHA,
        'native_t17_receipt_sha256':ORIGINAL_T17_SHA,'transport_host_receipt_sha256':T17_SHA,'helper_sha256':HELPER_SHA,'observation_source_sha256':OBSERVATION_SHA,
        'product_sha256':trial.PRODUCT_SHA,'harness_sha256':trial.HARNESS_SHA,
        'input_archives':{bundle+'.tar.gz':sha(inputs/(bundle+'.tar.gz')) for _,_,bundle,_,_ in BUNDLES},
        'external_provider_calls':0,'paid_provider_calls':0,'qualification':'NOT_A_T18_SCORED_RESULT','transport_overlay':paths})
    return own,source,binaries[0],binaries[1],chrome,next(case for case in cases if case['name']=='public_google_products')


def execute(root, output):
    own,source,product,harness,chrome,case=preflight(root,output)
    config={'product':str(product),'product_sha256':trial.PRODUCT_SHA,'harness':str(harness),
        'harness_sha256':trial.HARNESS_SHA,'tag':TAG,'binding':str(output/'process-binding.json'),
        'helper':str(own/'passive.py'),'helper_sha256':HELPER_SHA,'chrome':str(chrome),
        'observation':str(output/'input-observation.json'),'observation_source':str(source),'observation_sha256':OBSERVATION_SHA}
    config_path=output/'launcher-config.json';save(config_path,config)
    launcher=output/'observed-chrome'
    launcher.write_text('#!'+sys.executable+'\nimport sys\nsys.dont_write_bytecode=True\nsys.path.insert(0,'+repr(str(own))+')\nimport launcher\nlauncher.run('+repr(str(config_path))+',sys.argv[1:])\n')
    launcher.chmod(0o700)
    sample=trial.run_trial(1,product,harness,launcher,case,output)
    save(output/'trial-summary.json',sample)
    # The unchanged product may reap its Chrome wrapper just after closing Chrome.
    for _ in range(200):
        if (output/'input-observation.json').is_file(): break
        time.sleep(.025)
    observation=json.loads((output/'input-observation.json').read_bytes())
    binding=json.loads((output/'process-binding.json').read_bytes())
    command_record=json.loads((output/'attempt-1/command.json').read_bytes())
    assert binding['harness_pid'] == command_record['pid']
    assert binding['tag'] == observation['run_local_provenance']['public_run_tag'] == TAG
    assert binding['product_pid'] == observation['run_local_provenance']['owner_product_pid']
    assert binding['observer_exec_pid'] == observation['run_local_provenance']['observer_pid']
    assert binding['proc_exe_and_ppid_verified'] and binding['product_sha256'] == trial.PRODUCT_SHA and binding['harness_sha256'] == trial.HARNESS_SHA
    assert observation['owned_transport_cleanup'] == {'chrome_child_exited':True,'relay_workers_exited':True}
    assert observation['observed_script_sha256'] == OBSERVATION_SHA
    assert observation['observation_complete'] and observation['status'] == 'OBSERVED_SINGLE_PRODUCTS_INPUT'
    assert all(observation[name] is True for name in ('initial_exact_start_seen','initial_unique_products_anchor_seen',
               'products_geometry_matched_press','products_geometry_matched_release'))
    assert observation['counts'] == {'mouse_move':1,'mouse_press':1,'mouse_release':1,'mouse_press_acked':1,'mouse_release_acked':1,'other_input':0}
    assert observation['parser_or_provenance_gaps'] == [] and observation['decoder_error_codes'] == []
    assert observation['owned_session_count'] == 1 and observation['handshakes_observed'] == 1
    assert observation['trusted_dom_click_event_count'] is None and observation['external_effect'] == 'unknown'
    assert observation['raw_frames_saved'] is False and observation['added_cdp_commands'] == observation['responses_modified_or_dropped'] == 0
    verified = verify_t18_observation.verify(
        (output/'attempt-1/result.jsonl').read_bytes(),
        (output/'attempt-1/command.json').read_bytes(),
        (output/'input-observation.json').read_bytes(),
        (output/'process-binding.json').read_bytes(),
        platform='linux', route='local', tag=TAG)
    save(output/'observer-verification.json', verified)
    assert verified['source_commit'] == SOURCE and verified['observer_sha256'] == HELPER_SHA
    assert verified['observation_complete'] and verified['exact_destination_observed']
    assert verified['paid_run'] is False and verified['first_outcome']['run_id'] == sample['run_id']
    assert sample['status'] == 'verified'
    save(output/'acceptance.json',{'status':'PASS_NATIVE_LINUX_OBSERVER_PUBLIC_SMOKE','run_id':sample['run_id'],'tag':TAG,
        'source_commit':SOURCE,'helper_sha256':HELPER_SHA,'product_sha256':trial.PRODUCT_SHA,'harness_sha256':trial.HARNESS_SHA,
        'process_binding_sha256':sha(output/'process-binding.json'),'input_observation_sha256':sha(output/'input-observation.json'),
        'raw_case_sha256':sample['raw_sha256'],'observer_verification_sha256':sha(output/'observer-verification.json'),'one_start_task':True,'forms':0,'external_provider_calls':0,'paid_provider_calls':0,
        'qualification':'NOT_A_T18_SCORED_RESULT','trusted_dom_click_event_count':None,'external_effect':'unknown'})


def seal(output):
    inventory={str(path.relative_to(output)):sha(path) for path in output.rglob('*') if path.is_file() and 'unpacked' not in path.relative_to(output).parts}
    save(output/'evidence-map.json',inventory)
    tarpath=output.parent/'linux-observer-evidence.tar.gz'
    with tarfile.open(tarpath,'x:gz') as archive:
        for name in sorted(inventory)+['evidence-map.json']:
            path=output/name
            info=archive.gettarinfo(str(path),arcname=name)
            assert info.isfile();info.mode=0o600;info.uid=info.gid=0;info.uname=info.gname=''
            with path.open('rb') as handle: archive.addfile(info,handle)
    tarpath.chmod(0o600)
    save(output.parent/'linux-observer-archive.json',{'file':tarpath.name,'bytes':tarpath.stat().st_size,'sha256':sha(tarpath)})


def main():
    os.umask(0o077)
    parser=argparse.ArgumentParser();parser.add_argument('--root',required=True,type=Path);parser.add_argument('--output',required=True,type=Path)
    args=parser.parse_args();output=args.output.resolve();output.mkdir(mode=0o700)
    status=1
    try:
        execute(args.root.resolve(strict=True),output);status=0
    except Exception as error:
        save(output/'failure.json',{'status':'INCOMPLETE','error_class':type(error).__name__,
            'qualification':'NOT_A_T18_SCORED_RESULT','raw_case_rows_present':(output/'attempt-1/result.jsonl').is_file(),
            'evidence_scope':'available original files retained; no absent outcomes inferred'})
    finally:
        seal(output)
    return status


if __name__ == '__main__':
    raise SystemExit(main())
