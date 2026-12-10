"""Two separate original owned native late-response cases; no scored or live-provider work."""
import argparse
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tempfile

from native_helpers import command, extract_package, save
from validate import JOB, PACKAGE, REF, SOURCE, TREE, sha


def main():
    parser=argparse.ArgumentParser();parser.add_argument('--payload',type=Path,required=True);parser.add_argument('--evidence',type=Path,required=True);args=parser.parse_args()
    payload=args.payload.resolve(strict=True);evidence=args.evidence.resolve(strict=True);env=os.environ
    workspace=Path(env['GITHUB_WORKSPACE']).resolve(strict=True)
    assert evidence==workspace/'t19-deadline-linux-evidence'
    assert platform.system()=='Linux' and platform.machine()=='x86_64' and os.getuid()!=0 and sys.version_info[:3]==(3,13,5)
    release=platform.freedesktop_os_release();assert (release['ID'],release['VERSION_ID'])==('ubuntu','22.04')
    assert env['RUNNER_OS']=='Linux' and env['RUNNER_ARCH']=='X64' and env['RUNNER_ENVIRONMENT']=='github-hosted'
    assert env['GITHUB_REPOSITORY']=='HaffASE/decision-browser' and env['GITHUB_REF']==REF and env['GITHUB_JOB']==JOB
    assert env['GITHUB_RUN_ATTEMPT']=='1' and env['GITHUB_EVENT_NAME']=='push'
    assert not env.get('GH_TOKEN') and not env.get('GITHUB_TOKEN')
    event=json.loads(Path(env['GITHUB_EVENT_PATH']).read_bytes())
    assert event['ref']==REF and event['before']=='0'*40 and event['after']==env['GITHUB_SHA'] and event['forced'] is False
    def git(*args): return subprocess.check_output(['git',*args],cwd=workspace,text=True).strip()
    assert git('rev-list','--parents','-n','1','HEAD').split()==[env['GITHUB_SHA'],SOURCE]
    assert git('rev-parse','HEAD^1^{tree}')==TREE
    originals=set(git('ls-tree','-r','--name-only',SOURCE).splitlines())
    assert not originals & set(git('diff','--name-only',SOURCE,'HEAD').splitlines())
    save(evidence,'native-host.json',{'system':'Linux','machine':'x86_64','ubuntu':'22.04','uid':os.getuid(),'source_commit':SOURCE,'source_tree':TREE,
          'github_run_id':int(env['GITHUB_RUN_ID']),'github_run_attempt':1,'github_job':JOB,'github_sha':env['GITHUB_SHA'],
          'runner_environment':'github-hosted','original_product_paths_unchanged':True})
    inputs=Path(env['RUNNER_TEMP']).resolve()/'t19-deadline-aa87ece-input'
    assert inputs.is_dir() and not inputs.is_symlink()
    (evidence/'t17-inputs-confirmed.json').write_bytes((inputs/'t17-inputs.json').read_bytes())
    runtime=Path(tempfile.mkdtemp(prefix='jl.',dir='/tmp'));identity=runtime.stat()
    marker={'path':str(runtime),'uid':identity.st_uid,'device':identity.st_dev,'inode':identity.st_ino,'github_sha':env['GITHUB_SHA']}
    owner=runtime/'owner.json';owner.write_text(json.dumps(marker,sort_keys=True)+'\n');owner_sha=sha(owner.read_bytes())
    save(evidence,'runtime-ownership.json',dict(marker,marker_sha256=owner_sha))
    child={key:env[key] for key in ('PATH','LANG','LC_ALL') if key in env}
    case_records=[];case_roots=[];original_error=None
    try:
        extracted=extract_package(inputs/PACKAGE,runtime)
        command('dependency-helper',[sys.executable,'-B',payload/'install_dependencies.py','--payload',payload,'--runtime',runtime,'--evidence',evidence],child,runtime,evidence,600)
        child.update(HOME=str(runtime/'h'),TMPDIR=str(runtime/'t'),XDG_CONFIG_HOME=str(runtime/'x'))
        command('chrome-helper',[sys.executable,'-B',payload/'prepare_pinned_chrome.py','--scratch',runtime,'--evidence',evidence],child,runtime,evidence,240)
        chrome=Path(json.loads((evidence/'chrome-input.json').read_bytes())['extracted']['binary']).resolve(strict=True)
        cases=evidence/'cases';cases.mkdir()
        for engine in ('decision-browser','jev-ra'):
            for late in (True,):
                name=engine+('-late' if late else '-fast');destination=cases/name;destination.mkdir()
                case_root=Path(tempfile.mkdtemp(prefix='jd.',dir='/tmp'));case_identity=case_root.stat()
                case_marker={'path':str(case_root),'uid':case_identity.st_uid,'device':case_identity.st_dev,'inode':case_identity.st_ino}
                (case_root/'owner.json').write_text(json.dumps(case_marker,sort_keys=True)+'\n')
                case_roots.append(case_marker);save(destination,'runtime-ownership.json',case_marker)
                args=[runtime/'v/bin/python','-B',payload/'probe.py','--runtime',case_root,'--evidence',destination,
                      '--engine',engine,'--product',extracted,'--chrome',chrome]
                if late: args.append('--late')
                record={'name':name,'engine':engine,'late':late,'native_attempts':1,'runtime':str(case_root)}
                try:
                    command('native-probe',args,child,case_root,destination,140);record['exit_code']=0
                except Exception as error:
                    record.update(exit_code=1,error={'type':type(error).__name__,'message':str(error)})
                case_records.append(record)
        save(evidence,'case-runs.json',case_records)
    except BaseException as error:
        original_error={'type':type(error).__name__,'message':str(error)};save(evidence,'original-runner-error-before-cleanup.json',original_error)
        raise
    finally:
        rows=subprocess.check_output(['ps','-ax','-o','pid=','-o','command='],text=True)
        own_roots=[str(runtime)]+[row['path'] for row in case_roots]
        own=[row.strip() for row in rows.splitlines() if any(path in row for path in own_roots)]
        removed=[]
        for row in case_roots:
            path=Path(row['path']);current=path.stat()
            assert not path.is_symlink() and (current.st_uid,current.st_dev,current.st_ino)==(row['uid'],row['device'],row['inode'])
            assert json.loads((path/'owner.json').read_bytes())==row
            if not any(str(path) in line for line in own): shutil.rmtree(path);removed.append(str(path))
        current=runtime.stat();assert not runtime.is_symlink() and (current.st_uid,current.st_dev,current.st_ino)==(marker['uid'],marker['device'],marker['inode'])
        assert sha(owner.read_bytes())==owner_sha
        if not any(str(runtime) in line for line in own): shutil.rmtree(runtime);removed.append(str(runtime))
        save(evidence,'runtime-cleanup.json',{'runtime':str(runtime),'case_runtimes':case_roots,'removed_roots':removed,
             'remaining_owned_processes':own,'all_owned_roots_removed':len(removed)==len(own_roots),'original_error':original_error,
             'user_registry_paths_read_or_written':False,'owner_marker_sha256':owner_sha})
        assert not own and len(removed)==len(own_roots)
    assert len(case_records)==2 and all(row['exit_code']==0 for row in case_records),'original_native_case_failed_no_retry'


if __name__=='__main__': main()
