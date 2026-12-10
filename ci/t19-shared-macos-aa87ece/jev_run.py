"""One hosted Mac stock Jev native hard-limit case with a fresh verified venv."""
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

from jev_support import CHROME_SHA, REQUIREMENTS_SHA, requirements


def save(root,name,value):
    with (root/name).open('x') as output:
        json.dump(value,output,indent=2)
        output.write('\n')


def file_sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def host_gate(environment):
    assert platform.system()=='Darwin' and platform.machine()=='arm64' and os.getuid()!=0
    assert sys.version_info[:3]==(3,13,5) and platform.mac_ver()[0].split('.')[0]=='15'
    assert environment['RUNNER_OS']=='macOS' and environment['RUNNER_ARCH']=='ARM64'
    assert environment['RUNNER_ENVIRONMENT']=='github-hosted'
    assert environment['GITHUB_REF']=='refs/heads/codex/t19-macos-limits-aa87ece-keyless-20261210'
    assert environment['GITHUB_JOB']=='t19-shared-macos-arm64'
    assert environment['GITHUB_RUN_ATTEMPT']=='1' and environment['GITHUB_RUN_ID'].isdigit()


def main():
    parser=argparse.ArgumentParser()
    parser.add_argument('--chrome',type=Path,required=True)
    parser.add_argument('--case',choices=('wall75','attempts','bytes'),required=True)
    parser.add_argument('--evidence',type=Path,required=True)
    args=parser.parse_args()
    host_gate(os.environ)
    payload=Path(__file__).resolve().parent
    assert args.chrome.is_absolute() and args.evidence.is_absolute()
    chrome=args.chrome.resolve(strict=True)
    assert file_sha(chrome)==CHROME_SHA
    lock=payload/'jev_requirements.txt'
    assert file_sha(lock)==REQUIREMENTS_SHA
    pins=requirements(lock.read_bytes())
    assert pins['jev-ra']['version']=='0.2.8' and pins['browser-harness']['version']=='0.1.13'
    evidence=args.evidence.resolve()
    evidence.mkdir(parents=True,exist_ok=True)
    assert not list(evidence.iterdir()),'evidence_must_be_fresh'
    dependencies=evidence/'dependencies';dependencies.mkdir(mode=0o700)
    dependency_runtime=Path(tempfile.mkdtemp(prefix='jm.',dir='/tmp')).resolve(strict=True)
    dependency_identity=dependency_runtime.stat()
    runtime=None;runtime_identity=None;status=None;runner_error=None
    venue={key:os.environ[key] for key in ('RUNNER_OS','RUNNER_ARCH','RUNNER_ENVIRONMENT',
        'GITHUB_REF','GITHUB_JOB','GITHUB_RUN_ID','GITHUB_RUN_ATTEMPT')}
    save(evidence,'native-host.json',dict(venue,system='Darwin',machine='arm64',macos=platform.mac_ver()[0],
        python=platform.python_version(),engine='jev-ra',case=args.case))
    save(evidence,'dependency-runtime-ownership.json',{'runtime':str(dependency_runtime),'uid':dependency_identity.st_uid,
        'device':dependency_identity.st_dev,'inode':dependency_identity.st_ino})
    child={key:os.environ[key] for key in ('PATH','LANG','TERM') if key in os.environ}
    try:
        command=[sys.executable,'-B',str(payload/'jev_install.py'),'--payload',str(payload),
            '--runtime',str(dependency_runtime),'--evidence',str(dependencies)]
        with (evidence/'dependency-helper.stdout').open('x') as out,(evidence/'dependency-helper.stderr').open('x') as err:
            subprocess.run(command,cwd=dependency_runtime,env=child,stdin=subprocess.DEVNULL,stdout=out,stderr=err,
                timeout=600,check=True)
        runtime=Path(tempfile.mkdtemp(prefix='jd.',dir='/tmp')).resolve(strict=True)
        runtime_identity=runtime.stat()
        save(evidence,'runtime-wrapper-ownership.json',{'runtime':str(runtime),'uid':runtime_identity.st_uid,
            'device':runtime_identity.st_dev,'inode':runtime_identity.st_ino})
        child.update(HOME=str(dependency_runtime/'h'),TMPDIR=str(dependency_runtime/'t'),
            XDG_CONFIG_HOME=str(dependency_runtime/'x'),PYTHONDONTWRITEBYTECODE='1')
        command=[str(dependency_runtime/'v/bin/python'),'-B',str(payload/'jev_probe.py'),
            '--chrome',str(chrome),'--case',args.case,'--runtime',str(runtime),'--evidence',str(evidence)]
        with (evidence/'native-probe.stdout').open('x') as out,(evidence/'native-probe.stderr').open('x') as err:
            status=subprocess.run(command,cwd=runtime,env=child,stdin=subprocess.DEVNULL,stdout=out,stderr=err,timeout=180).returncode
        save(evidence,'native-probe-command.json',{'command':command,'exit_code':status,'native_attempts':1,
            'case':args.case,'environment_keys':sorted(child)})
    except Exception as error:
        runner_error={'type':type(error).__name__,'message':str(error)}
        save(evidence,'original-runner-error.json',runner_error)
    finally:
        roots=[(dependency_runtime,dependency_identity)]+([(runtime,runtime_identity)] if runtime else [])
        ps=subprocess.check_output(['ps','-ax','-o','pid=','-o','command='],text=True)
        remaining=[line.strip() for line in ps.splitlines() if any(str(root) in line for root,_ in roots)]
        for root,identity in roots:
            current=root.stat()
            assert not root.is_symlink() and root.parent==Path('/tmp').resolve()
            assert (current.st_uid,current.st_dev,current.st_ino)==(identity.st_uid,identity.st_dev,identity.st_ino)
        if not remaining:
            for root,_ in roots:
                shutil.rmtree(root)
        cleaned=not remaining and all(not root.exists() for root,_ in roots)
        save(evidence,'runtime-cleanup.json',{'runtime':str(runtime) if runtime else None,
            'runtime_removed':bool(runtime and not runtime.exists()),'dependency_runtime':str(dependency_runtime),
            'dependency_runtime_removed':not dependency_runtime.exists(),'remaining_owned_processes':remaining,
            'owner_identity_verified':True,'cleanup_verified':cleaned,'user_registry_paths_read_or_written':False})
    native=evidence/'native-case.json'
    dependency_proof=dependencies/'dependency-verification.json'
    save(evidence,'case-provenance.json',{'case':args.case,'venue':venue,'chrome_sha256':file_sha(chrome),
        'probe_sha256':file_sha(payload/'jev_probe.py'),'native_case_sha256':file_sha(native) if native.exists() else None,
        'dependency_verification_sha256':file_sha(dependency_proof) if dependency_proof.exists() else None,
        'runner_error':runner_error,'native_probe_exit_code':status,'cleanup_verified':cleaned})
    return 0 if status==0 and cleaned and runner_error is None else 1


if __name__=='__main__':
    raise SystemExit(main())
