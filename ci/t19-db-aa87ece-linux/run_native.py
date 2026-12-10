"""Hosted native gate, project-scoped frozen installer and one original probe."""
import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import platform
import shutil
import signal
import subprocess
import sys
import tarfile
import tempfile
import tomllib

from validate import ARCHIVE_SHA, BINARY_SHA, BUNDLE, JOB, PACKAGE, REF, SOURCE, TREE, sha


def save(root,name,value):
    with (root/name).open('x') as output: json.dump(value,output,indent=2);output.write('\n')


def extract_package(archive,root):
    assert archive.is_file() and not archive.is_symlink() and sha(archive.read_bytes())==ARCHIVE_SHA
    with tarfile.open(archive,'r:gz') as source:
        members=source.getmembers();assert len(members)==8 and len({m.name for m in members})==8
        for member in members:
            path=PurePosixPath(member.name)
            assert path.parts and path.parts[0]==BUNDLE and not path.is_absolute() and '..' not in path.parts
            assert member.isfile() or member.isdir()
            assert not member.mode & 0o7000 and member.size<=64*1024*1024
        def content(leaf):
            member=source.getmember(BUNDLE+'/'+leaf);assert member.isfile()
            return source.extractfile(member).read()
        manifest=json.loads(content('manifest.json'))
        assert manifest['target']=='x86_64-unknown-linux-gnu' and manifest['sha256']==BINARY_SHA
        binary=content('bin/decision-browser')
        assert sha(binary)==BINARY_SHA and binary[:6]==b'\x7fELF\x02\x01' and binary[18:20]==b'\x3e\x00'
        for line in content('SHA256SUMS').decode().splitlines():
            digest,leaf=line.split('  ',1);assert sha(content(leaf))==digest
        source.extractall(root,filter='data')
    executable=root/BUNDLE/'bin/decision-browser';assert sha(executable.read_bytes())==BINARY_SHA
    return executable


def command(label,args,env,cwd,evidence,timeout=180):
    with (evidence/(label+'.stdout')).open('xb') as out,(evidence/(label+'.stderr')).open('xb') as err:
        process=subprocess.Popen(list(map(str,args)),env=env,cwd=cwd,stdin=subprocess.DEVNULL,stdout=out,stderr=err,start_new_session=True)
        try: code=process.wait(timeout=timeout)
        except BaseException:
            os.killpg(process.pid,signal.SIGTERM)
            try: process.wait(timeout=8)
            except subprocess.TimeoutExpired: os.killpg(process.pid,signal.SIGKILL);process.wait(timeout=8)
            raise
    save(evidence,label+'-command.json',{'command':list(map(str,args)),'exit_code':code,'environment_keys':sorted(env)})
    assert code==0,label+' failed'


def main():
    parser=argparse.ArgumentParser();parser.add_argument('--payload',type=Path,required=True);parser.add_argument('--evidence',type=Path,required=True);args=parser.parse_args()
    payload=args.payload.resolve(strict=True);evidence=args.evidence.resolve(strict=True);env=os.environ
    workspace=Path(env['GITHUB_WORKSPACE']).resolve(strict=True)
    assert evidence==workspace/'t19-db-linux-evidence'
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
    changed=set(git('diff','--name-only',SOURCE,'HEAD').splitlines());assert not originals & changed
    host={'system':'Linux','machine':'x86_64','ubuntu':'22.04','uid':os.getuid(),'source_commit':SOURCE,'source_tree':TREE,
          'github_run_id':int(env['GITHUB_RUN_ID']),'github_run_attempt':1,'github_job':JOB,'github_sha':env['GITHUB_SHA'],
          'runner_environment':'github-hosted','original_product_paths_unchanged':True}
    save(evidence,'native-host.json',host)
    inputs=Path(env['RUNNER_TEMP']).resolve()/'t19-db-aa87ece-input'
    assert inputs.is_dir() and not inputs.is_symlink()
    (evidence/'t17-inputs-confirmed.json').write_bytes((inputs/'t17-inputs.json').read_bytes())
    runtime=Path(tempfile.mkdtemp(prefix='jl.',dir='/tmp'));identity=runtime.stat()
    marker={'path':str(runtime),'uid':identity.st_uid,'device':identity.st_dev,'inode':identity.st_ino,'github_sha':env['GITHUB_SHA']}
    owner=runtime/'owner.json';owner.write_text(json.dumps(marker,sort_keys=True)+'\n');owner_sha=sha(owner.read_bytes())
    save(evidence,'runtime-ownership.json',dict(marker,marker_sha256=owner_sha))
    child={key:env[key] for key in ('PATH','LANG','LC_ALL') if key in env}
    for name in ('h','x','s','k','t'): (runtime/name).mkdir(mode=0o700)
    child.update(HOME=str(runtime/'h'),TMPDIR=str(runtime/'t'),XDG_CONFIG_HOME=str(runtime/'x'),XDG_STATE_HOME=str(runtime/'s'),XDG_CACHE_HOME=str(runtime/'k'))
    project=runtime/'project';project.mkdir();registration=project/'.codex/config.toml';registration.parent.mkdir()
    registration.write_text('project_doc_max_bytes = 65536\n')
    extracted=None;installed=None;uninstalled=False;original_error=None
    try:
        executable=extract_package(inputs/PACKAGE,runtime);extracted=executable
        command('venv',[sys.executable,'-m','venv',runtime/'v'],child,runtime,evidence)
        python=runtime/'v/bin/python'
        command('observer-dependency',[python,'-m','pip','--isolated','install','--disable-pip-version-check','--index-url','https://pypi.org/simple',
            '--require-hashes','--only-binary=:all:','--no-deps','--report',evidence/'observer-install-report.json','-r',payload/'requirements-observer.txt'],child,runtime,evidence,600)
        command('chrome-helper',[sys.executable,'-B',payload/'prepare_pinned_chrome.py','--scratch',runtime,'--evidence',evidence],child,runtime,evidence,240)
        command('install',[executable,'install','codex','--project',project,'--admission','task_scope','--json'],child,project,evidence)
        config=tomllib.loads(registration.read_text());record=config['mcp_servers']['decision_browser'];installed=Path(record['command']).resolve(strict=True)
        assert installed.is_relative_to(runtime) and sha(installed.read_bytes())==BINARY_SHA
        assert record['args']==['serve','--admission','task_scope'] and config['project_doc_max_bytes']==65536
        save(evidence,'installed.json',{'archive_sha256':ARCHIVE_SHA,'extracted_sha256':sha(executable.read_bytes()),'installed_sha256':sha(installed.read_bytes()),
             'registration':record,'registered_args':record['args'],'launched_registered_command':True,'unrelated_setting_preserved':True})
        command('probe',[python,'-B',payload/'probe.py','--runtime',runtime,'--evidence',evidence,'--binary',installed],child,runtime,evidence,140)
    except BaseException as error:
        original_error={'type':type(error).__name__,'message':str(error)}
        save(evidence,'original-runner-error-before-cleanup.json',original_error)
        raise
    finally:
        if extracted and installed:
            try:
                command('uninstall',[extracted,'uninstall','codex','--project',project,'--json'],child,project,evidence)
                remaining=tomllib.loads(registration.read_text())
                uninstalled='decision_browser' not in remaining.get('mcp_servers',{}) and remaining['project_doc_max_bytes']==65536
            except Exception as error: save(evidence,'uninstall-error.json',{'type':type(error).__name__,'message':str(error)})
        current=runtime.stat();assert (current.st_uid,current.st_dev,current.st_ino)==(marker['uid'],marker['device'],marker['inode'])
        assert sha(owner.read_bytes())==owner_sha and not runtime.is_symlink()
        profiles=list((runtime/'t').glob('decision-browser-rust-cdp-*'))
        rows=subprocess.check_output(['ps','-ax','-o','pid=','-o','command='],text=True)
        own=[row.strip() for row in rows.splitlines() if str(runtime) in row]
        removed=False
        if not own: shutil.rmtree(runtime);removed=not runtime.exists()
        save(evidence,'runtime-cleanup.json',{'runtime':str(runtime),'runtime_removed':removed,'remaining_owned_processes':own,
            'profiles_remaining':list(map(str,profiles)),'registration_uninstalled':uninstalled,'original_error':original_error,
            'user_registry_paths_read_or_written':False,'owner_marker_sha256':owner_sha})
        assert not own and removed and not profiles and uninstalled


if __name__=='__main__': main()
