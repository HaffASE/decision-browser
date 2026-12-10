"""Public portable entry for one keyless hosted native Jev step diagnostic."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tempfile

from jev_support import CASES,PLATFORMS,REF,REQUIREMENTS_SHA


def save(root,name,value):
    with (root/name).open('x') as output:
        json.dump(value,output,indent=2);output.write('\n')


def digest(path):return hashlib.sha256(path.read_bytes()).hexdigest()


def host_facts(environment):
    selected='macos' if platform.system()=='Darwin' else 'linux'
    pin=PLATFORMS[selected]
    assert platform.system()==pin['system'] and platform.machine()==pin['machine'] and os.getuid()!=0
    assert sys.version_info[:3]==(3,13,5)
    assert environment['RUNNER_OS']==pin['runner_os'] and environment['RUNNER_ARCH']==pin['runner_arch']
    assert environment['RUNNER_ENVIRONMENT']=='github-hosted'
    assert environment['GITHUB_REF']==REF and environment['GITHUB_JOB']==pin['job']
    assert environment['GITHUB_RUN_ATTEMPT']=='1' and environment['GITHUB_RUN_ID'].isdigit()
    if selected=='macos':assert platform.mac_ver()[0].split('.')[0]=='15'
    else:
        release=platform.freedesktop_os_release()
        assert release['ID']=='ubuntu' and release['VERSION_ID']=='22.04'
    return {'platform':selected,'system':platform.system(),'machine':platform.machine(),'python':platform.python_version(),
        'uid':os.getuid(),'source_commit':'aa87ece2878ded0b08362456d49e79d7a4ffd799',
        'github_run_id':environment['GITHUB_RUN_ID'],'github_job':environment['GITHUB_JOB'],
        'github_sha':environment['GITHUB_SHA'],'github_ref':environment['GITHUB_REF'],
        'run_attempt':1,'runner_environment':environment['RUNNER_ENVIRONMENT']}


def main():
    parser=argparse.ArgumentParser()
    parser.add_argument('--case',choices=CASES,required=True)
    parser.add_argument('--evidence',type=Path,required=True)
    parser.add_argument('--chrome',type=Path,required=True)
    args=parser.parse_args()
    facts=host_facts(os.environ);selected=facts['platform']
    assert args.chrome.is_absolute() and args.evidence.is_absolute()
    chrome=args.chrome.resolve(strict=True)
    assert digest(chrome)==PLATFORMS[selected]['binary_sha256']
    launcher=Path(__file__).resolve().parent
    assert digest(launcher/'jev_requirements.txt')==REQUIREMENTS_SHA
    evidence=args.evidence.resolve();evidence.mkdir(parents=True,exist_ok=True)
    assert not list(evidence.iterdir()),'fresh_evidence_required'
    dependencies=evidence/'dependencies';dependencies.mkdir(mode=0o700)
    save(evidence,'native-host.json',facts)
    dependency_root=Path(tempfile.mkdtemp(prefix='jm.',dir='/tmp')).resolve(strict=True)
    roots=[(dependency_root,dependency_root.stat())]
    runtime=None;exit_code=None;failure=None
    child={key:os.environ[key] for key in ('PATH','LANG','TERM') if key in os.environ}
    try:
        command=[sys.executable,'-B',str(launcher/'jev_install.py'),'--payload',str(launcher),
            '--runtime',str(dependency_root),'--evidence',str(dependencies)]
        with (evidence/'dependency-helper.stdout').open('x') as stdout,(evidence/'dependency-helper.stderr').open('x') as stderr:
            subprocess.run(command,cwd=dependency_root,env=child,stdin=subprocess.DEVNULL,stdout=stdout,stderr=stderr,
                timeout=600,check=True)
        runtime=Path(tempfile.mkdtemp(prefix='js.',dir='/tmp')).resolve(strict=True)
        roots.append((runtime,runtime.stat()))
        save(evidence,'runtime-ownership.json',{'runtime':str(runtime),'uid':roots[-1][1].st_uid,
            'device':roots[-1][1].st_dev,'inode':roots[-1][1].st_ino})
        child.update(HOME=str(dependency_root/'h'),TMPDIR=str(dependency_root/'t'),XDG_CONFIG_HOME=str(dependency_root/'x'),
            PYTHONDONTWRITEBYTECODE='1')
        command=[str(dependency_root/'v/bin/python'),'-B',str(launcher/'native_probe.py'),'--case',args.case,
            '--evidence',str(evidence),'--chrome',str(chrome),'--runtime',str(runtime),'--platform',selected]
        with (evidence/'native-probe.stdout').open('x') as stdout,(evidence/'native-probe.stderr').open('x') as stderr:
            exit_code=subprocess.run(command,cwd=runtime,env=child,stdin=subprocess.DEVNULL,stdout=stdout,stderr=stderr,timeout=150).returncode
        save(evidence,'native-probe-command.json',{'command':command,'exit_code':exit_code,'native_attempts':1,
            'environment_keys':sorted(child)})
    except Exception as error:
        failure={'type':type(error).__name__,'message':str(error)}
        save(evidence,'original-runner-error.json',failure)
    finally:
        listing=subprocess.check_output(['ps','-ax','-ww','-o','pid=','-o','command='],text=True)
        remaining=[line.strip() for line in listing.splitlines() if any(str(root) in line for root,_ in roots)]
        for root,identity in roots:
            current=root.stat()
            assert not root.is_symlink() and root.parent==Path('/tmp').resolve()
            assert (current.st_uid,current.st_dev,current.st_ino)==(identity.st_uid,identity.st_dev,identity.st_ino)
        if not remaining:
            for root,_ in roots:shutil.rmtree(root)
        cleaned=not remaining and all(not root.exists() for root,_ in roots)
        save(evidence,'runtime-cleanup.json',{'runtime':str(runtime) if runtime else None,
            'runtime_removed':bool(runtime and not runtime.exists()),'dependency_runtime':str(dependency_root),
            'dependency_runtime_removed':not dependency_root.exists(),'owner_identity_verified':True,
            'remaining_owned_processes':remaining,'cleanup_verified':cleaned})
    save(evidence,'launcher-result.json',{'case_kind':args.case,'platform':selected,'native_probe_exit_code':exit_code,
        'runner_error':failure,'cleanup_verified':cleaned,'source_hashes':{
            str(path.relative_to(launcher.parent)):digest(path) for directory in (launcher,launcher.parent/'cases')
            for path in directory.iterdir() if path.is_file() and (path.suffix=='.py' or path.name=='jev_requirements.txt')}})
    from verify_native import assess
    proof=assess(evidence,args.case,selected)
    print(json.dumps(proof))
    return 0 if proof['status']=='PASS_NATIVE_JEV_STEP_CASE' else 1


if __name__=='__main__':raise SystemExit(main())
