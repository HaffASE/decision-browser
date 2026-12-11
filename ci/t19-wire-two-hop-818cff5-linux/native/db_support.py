import hashlib
import json
from pathlib import Path,PurePosixPath
import struct
import tarfile
import sys
SOURCE='818cff58f1db11a4ad80440168cd6987c4cea61c'
TREE='a83a674f10d9f9527a5e733b73ace7a9232b3787'
BUNDLE='decision-browser-0.4.0-aarch64-apple-darwin'
ARCHIVE=BUNDLE+'.tar.gz'
CHROME_VERSION='160.0.8195.19'
CHROME_SHA='8ea845f35af88a28249d24ec69fd0822a9d1cba79a6f351ae4e26d16dab7e7cb'
ARCHIVE_SHA='11a0aaf5ac099d0d03e356483e795e53a1f3aeff9347a1e53fcf263686be33f6'
BINARY_SHA='f8909a4a3e1dcbeaf10aaf573d1b9d4d0f2ded535cfbe5cfe505b1f24f89b216'
if sys.platform == 'linux':
    BUNDLE='decision-browser-0.4.0-x86_64-unknown-linux-gnu'
    ARCHIVE=BUNDLE+'.tar.gz'
    CHROME_SHA='eee6647fcd39aee31cbc3e343fc9bf36193baf72d7d984bd6cbf4d131711fcf9'
    ARCHIVE_SHA='051a18ade918fbbce182467207193784c3c5b12e55c60d54e0013c897c8d5dad'
    BINARY_SHA='ef6917768b2aaff88e746eff65f788b727c7fabe89dad4cb6184f322107b0795'
LIMITS={'max_steps':24,'max_provider_calls':12,'max_seconds':75,'max_input_bytes':131072}
def sha(data):return hashlib.sha256(data).hexdigest()
def file_sha(path):
    with path.open('rb') as source:return hashlib.file_digest(source,'sha256').hexdigest()
def save(root,name,value):
    with (root/name).open('x') as output:json.dump(value,output,indent=2);output.write('\n')

def extract_package(archive,destination,proof):
    assert destination.is_dir() and not destination.is_symlink() and not (destination/BUNDLE).exists()
    assert archive.is_file() and not archive.is_symlink() and file_sha(archive)==proof['archive_sha256']
    expected={BUNDLE,BUNDLE+'/bin',BUNDLE+'/bin/decision-browser',BUNDLE+'/LICENSE',BUNDLE+'/THIRD_PARTY_NOTICES.md',
              BUNDLE+'/README.md',BUNDLE+'/manifest.json',BUNDLE+'/SHA256SUMS'}
    with tarfile.open(archive,'r:gz') as package:
        members=package.getmembers();assert len(members)==8
        assert {entry.name.rstrip('/') for entry in members}==expected
        assert len({entry.name.rstrip('/') for entry in members})==8
        assert sum(entry.size for entry in members)<=96*1024*1024
        for entry in members:
            relative=PurePosixPath(entry.name)
            assert not relative.is_absolute() and '\\' not in entry.name
            assert all(part not in ('','.','..') for part in entry.name.rstrip('/').split('/'))
            assert entry.isfile() or entry.isdir()
            assert not entry.mode & 0o7000 and 0<=entry.size<=64*1024*1024
        def content(leaf):
            member=package.getmember(BUNDLE+'/'+leaf);assert member.isfile()
            return package.extractfile(member).read()
        assert json.loads(content('manifest.json'))==proof['bundle_manifest']
        binary=content('bin/decision-browser');assert sha(binary)==proof['binary_sha256']
        assert len(binary)>=64
        if sys.platform == 'darwin':
            assert binary[:4]==b'\xcf\xfa\xed\xfe'
            assert struct.unpack_from('<I',binary,4)[0]==0x0100000c and struct.unpack_from('<I',binary,12)[0]==2
        else:
            assert sys.platform == 'linux' and binary[:6]==b'\x7fELF\x02\x01'
            assert struct.unpack_from('<H',binary,18)[0]==62
        assert package.getmember(BUNDLE+'/bin/decision-browser').mode & 0o111
        assert content('SHA256SUMS').decode().splitlines()==[proof['binary_sha256']+'  bin/decision-browser']
        package.extractall(destination,filter='data')
    binary=destination/BUNDLE/'bin/decision-browser';assert file_sha(binary)==proof['binary_sha256']
    return binary

