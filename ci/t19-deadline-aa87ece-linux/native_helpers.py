"""Frozen native project install helper reuse; no runtime on import."""
import json
import os
from pathlib import Path, PurePosixPath
import signal
import subprocess
import tarfile
from validate import ARCHIVE_SHA, BINARY_SHA, BUNDLE, sha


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
