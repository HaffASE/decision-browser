"""Offline native benchmark builder/packager. No browser or task is launched."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import struct
import subprocess
import tarfile
import tempfile

from prepare_source import FEATURE,SOURCE,TREE,prepare,sha

HERE=Path(__file__).resolve().parent
SUPPORTED={'aarch64-apple-darwin':('Darwin','arm64','darwin','arm64'),
           'x86_64-unknown-linux-gnu':('Linux','x86_64','linux','x64')}


def save(root,name,value):(root/name).write_text(json.dumps(value,indent=2)+'\n')


def run(root,label,args,env,cwd):
    with (root/(label+'.stdout')).open('xb') as stdout,(root/(label+'.stderr')).open('xb') as stderr:
        result=subprocess.run(list(map(str,args)),env=env,cwd=cwd,stdin=subprocess.DEVNULL,stdout=stdout,stderr=stderr)
    assert result.returncode==0,label+' failed; original output retained'


def validate_archive(archive,binary_sha,target):
    bundle='decision-browser-0.4.0-'+target
    expected={bundle,bundle+'/bin',bundle+'/bin/decision-browser',bundle+'/LICENSE',bundle+'/THIRD_PARTY_NOTICES.md',bundle+'/README.md',bundle+'/manifest.json',bundle+'/SHA256SUMS'}
    with tarfile.open(archive,'r:gz') as package:
        members=package.getmembers();assert len(members)==8
        assert {item.name.rstrip('/') for item in members}==expected
        assert all(item.isfile() or item.isdir() for item in members)
        binary=package.extractfile(bundle+'/bin/decision-browser').read();assert sha(binary)==binary_sha
        if target=='aarch64-apple-darwin':
            assert binary[:4]==b'\xcf\xfa\xed\xfe' and struct.unpack_from('<I',binary,4)[0]==0x0100000c and struct.unpack_from('<I',binary,12)[0]==2
        else:assert binary[:6]==b'\x7fELF\x02\x01' and binary[18:20]==b'\x3e\x00'
        manifest=json.loads(package.extractfile(bundle+'/manifest.json').read())
        assert manifest=={'format':1,'version':'0.4.0','target':target,'platform':SUPPORTED[target][2],
            'arch':SUPPORTED[target][3],'file':'decision-browser','sha256':binary_sha}
        assert package.extractfile(bundle+'/SHA256SUMS').read().decode()==binary_sha+'  bin/decision-browser\n'
        for item in members:
            if item.isfile():assert not re.search(rb'/(?:Users|home)/[A-Za-z0-9._-]+/',package.extractfile(item).read()),'workstation path in bundle member '+item.name
    return manifest


def verify_rustc_metadata(text,target,expected=None):
    version=re.search(r'^rustc ([0-9]+\.[0-9]+\.[0-9]+)',text,re.MULTILINE)
    host=re.search(r'^host: (.+)$',text,re.MULTILINE)
    assert version and host and host.group(1)==target,'rustc host does not match native target'
    actual=version.group(1)
    assert tuple(map(int,actual.split('.'))) >= (1,100,0),'compiler is below the exact source rust-version'
    if expected is not None:assert actual==expected,'explicit rustc version pin mismatch'
    return actual


def build(archive,output,target,cargo_home=None,expected_rustc=None):
    assert target in SUPPORTED and (platform.system(),platform.machine())==SUPPORTED[target][:2]
    assert archive.is_absolute() and archive.is_file() and output.is_absolute() and not output.exists()
    output.mkdir(mode=0o700)
    save(output,'started.json',{'status':'BENCHMARK_NATIVE_BUILD_PENDING','source_commit':SOURCE,'source_tree':TREE,'target':target,
         'feature':FEATURE,'native_task_starts':0,'chrome_starts':0,'network_fetches':0})
    with tempfile.TemporaryDirectory(prefix='db-step-package-') as temporary:
        scratch=Path(temporary).resolve(strict=True);source=scratch/'source';target_dir=scratch/'target'
        (scratch/'tmp').mkdir(mode=0o700)
        proof=prepare(archive,source,output/'source-proof.json')
        env={name:os.environ[name] for name in ('PATH','HOME','LANG','LC_ALL','TERM','RUSTUP_HOME','RUSTUP_TOOLCHAIN','CARGO_HOME') if name in os.environ}
        if cargo_home is not None:
            assert cargo_home.is_absolute() and cargo_home.is_dir();env['CARGO_HOME']=str(cargo_home)
        remaps=['--remap-path-prefix='+str(Path.home())+'=/t19-home',
                '--remap-path-prefix='+str(scratch)+'=/t19-benchmark-aa87ece']
        if env.get('CARGO_HOME'):remaps.append('--remap-path-prefix='+env['CARGO_HOME']+'=/t19-cargo')
        env.update(CARGO_TARGET_DIR=str(target_dir),CARGO_NET_OFFLINE='true',RUSTFLAGS=' '.join(remaps),COPYFILE_DISABLE='1',TMPDIR=str(scratch/'tmp'))
        run(output,'rustc-version',['rustc','--version','--verbose'],env,source)
        if expected_rustc is None:
            explicit=re.match(r'^([0-9]+\.[0-9]+\.[0-9]+)(?:-|$)',env.get('RUSTUP_TOOLCHAIN',''))
            if explicit:expected_rustc=explicit.group(1)
        rustc_version=verify_rustc_metadata((output/'rustc-version.stdout').read_text(),target,expected_rustc)
        common=['cargo','test','--offline','--locked','--manifest-path',source/'Cargo.toml','--lib','--no-default-features']
        run(output,'feature-tests',common+['--features',FEATURE,'task_runner::benchmark_step_limit_tests::','--','--nocapture'],env,source)
        run(output,'feature-deadline-test',common+['--features',FEATURE,'task_runner::tests::budget_deadline_before_admission_reports_zero_steps','--','--exact','--nocapture'],env,source)
        run(output,'default-deadline-test',common+['task_runner::tests::budget_deadline_before_admission_reports_zero_steps','--','--exact','--nocapture'],env,source)
        assert '5 passed; 0 failed;' in (output/'feature-tests.stdout').read_text()
        assert '1 passed; 0 failed;' in (output/'feature-deadline-test.stdout').read_text()
        assert '1 passed; 0 failed;' in (output/'default-deadline-test.stdout').read_text()
        args=['cargo','build','--offline','--locked','--manifest-path',source/'Cargo.toml','--release','--target',target,
              '--bin','decision-browser','--no-default-features','--features',FEATURE,'--message-format=json']
        run(output,'cargo-release',args,env,source)
        artifacts=[json.loads(line) for line in (output/'cargo-release.stdout').read_text().splitlines() if line.startswith('{')]
        products=[row for row in artifacts if row.get('reason')=='compiler-artifact' and row['target']['name']=='decision-browser' and row.get('executable')]
        product,=products;assert FEATURE in product['features'] and product['profile']['test'] is False
        binary=Path(product['executable']);assert binary==target_dir/target/'release/decision-browser'
        binary_sha=sha(binary.read_bytes())
        candidate=output/'candidate'
        run(output,'packager',['sh',source/'scripts/build-native-release.sh','--manifest-path',source/'Cargo.toml',
            '--binary',binary,'--target',target,'--version','0.4.0','--output',candidate],env,source)
        name='decision-browser-0.4.0-'+target+'.tar.gz';package=candidate/name
        manifest=validate_archive(package,binary_sha,target)
        assert (candidate/'SHA256SUMS').read_text()==sha(package.read_bytes())+'  '+name+'\n'
        for name in ('smoke-home','smoke-state','smoke-tmp'):(scratch/name).mkdir(mode=0o700)
        smoke_env=dict(env,HOME=str(scratch/'smoke-home'),CODEX_HOME=str(scratch/'smoke-state'),TMPDIR=str(scratch/'smoke-tmp'),
                       DECISION_BROWSER_CONFIG_FILE=str(scratch/'absent-profile.json'))
        assert 'DECISION_BROWSER_CHROME' not in smoke_env
        run(output,'package-smoke',['sh',source/'scripts/smoke-native-package.sh',candidate],smoke_env,source)
        assert 'installation, upgrade, recovery preview, uninstall and six-tool discovery passed' in (output/'package-smoke.stdout').read_text()
        after={str(p.relative_to(source)):sha(p.read_bytes()) for p in source.rglob('*') if p.is_file()}
        assert after['Cargo.lock']==proof['original_cargo_lock_sha256']
        assert sha(json.dumps(after,sort_keys=True).encode())==proof['patched_source_inventory_sha256']
        result={'status':'PASS','source_commit':SOURCE,'source_tree':TREE,'archive_filename':package.name,
           'archive_sha256':sha(package.read_bytes()),'binary_sha256':binary_sha,'bundle_root':'decision-browser-0.4.0-'+target,
           'bundle_manifest':manifest,'archive_members':8,'private_paths_absent':True,'smoke_pass':True,
           'benchmark_feature':{'name':FEATURE,'enabled':True,'default':False,'patch_sha256':proof['patch_sha256'],
              'compile_args':['--no-default-features','--features',FEATURE],'cargo_compiler_artifact_features':product['features'],
              'source_inventory_sha256':proof['patched_source_inventory_sha256']},
           'overlay_source_proof_sha256':sha((output/'source-proof.json').read_bytes()),
           'source_patch_sha256':proof['patch_sha256'],'original_source_file_count':proof['original_file_count'],
           'target':target,'host':{'system':platform.system(),'machine':platform.machine()},
           'rustc_version':rustc_version,'expected_rustc_version':expected_rustc,
           'tests':{'feature_unit':5,'feature_deadline':1,'default_deadline':1},
           'smoke_scope':'Unmodified package lifecycle and offline MCP initialize/tools/list/capabilities only; empty executable PATH and absent profile; no DECISION_BROWSER_CHROME, probe-browser or start_task.',
           'native_task_starts':0,'chrome_starts':0,'provider_model_calls':0,'external_network_fetches':0,
           'full_T17':False,'score':None,'qualification':'G007_BENCHMARK_BUILD_ONLY_G006_UNCHANGED',
           'evidence':['benchmark:started_operations=N','benchmark:started_operations_limit=24','budget:exhausted=started_operations']}
        save(output,'build.json',result)
        return result


def main():
    parser=argparse.ArgumentParser()
    for name in ('source-archive','output'):parser.add_argument('--'+name,type=Path,required=True)
    parser.add_argument('--target',choices=sorted(SUPPORTED),required=True);parser.add_argument('--cargo-home',type=Path)
    parser.add_argument('--expected-rustc-version')
    args=parser.parse_args()
    try:print(json.dumps(build(args.source_archive,args.output,args.target,args.cargo_home,args.expected_rustc_version),indent=2))
    except Exception as error:
        if args.output.is_dir():save(args.output,'original-build-error.json',{'type':type(error).__name__,'message':str(error)})
        raise


if __name__=='__main__':main()
