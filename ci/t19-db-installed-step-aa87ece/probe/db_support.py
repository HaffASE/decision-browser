"""Scoped package inputs and common installed native case constants."""
import hashlib
import json
from pathlib import Path,PurePosixPath
import platform
import re
import struct
import tarfile

SOURCE='aa87ece2878ded0b08362456d49e79d7a4ffd799'
TREE='7b18e392343d29fada3923189b6623b280e08cb1'
FEATURE='benchmark-step-limit'
CASE_NAMES=('ordinary_below','diagnostic_boundary','stock_boundary')
CANONICAL_LIMITS={'max_steps':24,'max_provider_calls':12,'max_seconds':75,'max_input_bytes':131072}
DIAGNOSTIC_LIMITS={'max_steps':30,'max_provider_calls':30,'max_seconds':75,'max_input_bytes':131072}
CHROME_VERSION='160.0.8195.19'
PLATFORMS={
    'linux':{'system':'Linux','machine':'x86_64','target':'x86_64-unknown-linux-gnu','platform':'linux','arch':'x64',
             'chrome_sha256':'eee6647fcd39aee31cbc3e343fc9bf36193baf72d7d984bd6cbf4d131711fcf9'},
    'macos':{'system':'Darwin','machine':'arm64','target':'aarch64-apple-darwin','platform':'darwin','arch':'arm64',
             'chrome_sha256':'8ea845f35af88a28249d24ec69fd0822a9d1cba79a6f351ae4e26d16dab7e7cb'},
}
PLATFORM_NAME='macos' if platform.system()=='Darwin' else 'linux'
CHROME_SHA=PLATFORMS[PLATFORM_NAME]['chrome_sha256']
BENCHMARK_LIMIT_MARKER='benchmark:started_operations_limit=24'
BENCHMARK_COUNT_PREFIX='benchmark:started_operations='
BENCHMARK_DENIAL_MARKER='budget:exhausted=started_operations'
FEATURE_PATCH_SHA='32c09eb265701da49f720c50e2c0a28ebe60febf903918f36eec679825e08f3b'


def sha(data):return hashlib.sha256(data).hexdigest()


def file_sha(path):
    with path.open('rb') as source:return hashlib.file_digest(source,'sha256').hexdigest()


def save(root,name,value):
    with (root/name).open('x') as output:json.dump(value,output,indent=2);output.write('\n')


def limits_for(kind):return dict(CANONICAL_LIMITS if kind=='ordinary_below' else DIAGNOSTIC_LIMITS)


def expected_target(kind):return 2 if kind=='ordinary_below' else 25


def validate_proof(proof,kind,platform_name):
    pin=PLATFORMS[platform_name]
    assert proof['status']=='PASS' and proof['source_commit']==SOURCE and proof['source_tree']==TREE
    assert proof['smoke_pass'] is True
    if kind=='stock_boundary':
        assert platform_name=='macos' and proof['private_paths_absent'] is False and proof['local_only'] is True
        assert proof['archive_sha256']=='24f7a70d6eda90388ce4f0a61af97350792550ad64da3aa5af9f395486360228'
        assert proof['binary_sha256']=='3239be289c50b05b8fe8a8ba444ed480c975b24a571054eea849f52be46d3e69'
    else:assert proof['private_paths_absent'] is True
    bundle='decision-browser-0.4.0-'+pin['target']
    assert proof['archive_filename']==bundle+'.tar.gz' and proof['bundle_root']==bundle
    for name in ('archive_sha256','binary_sha256'):assert re.fullmatch('[a-f0-9]{64}',proof[name])
    expected={'format':1,'version':'0.4.0','target':pin['target'],'platform':pin['platform'],'arch':pin['arch'],
              'file':'decision-browser','sha256':proof['binary_sha256']}
    assert proof['bundle_manifest']==expected
    feature=proof.get('benchmark_feature',{})
    if kind=='stock_boundary':assert not feature.get('enabled',False)
    else:
        assert feature['enabled'] is True and feature['name']==FEATURE
        assert feature['default'] is False and feature['patch_sha256']==proof['source_patch_sha256']==FEATURE_PATCH_SHA
        assert feature['compile_args']==['--no-default-features','--features',FEATURE]
        assert feature['cargo_compiler_artifact_features']==[FEATURE]
        assert re.fullmatch('[a-f0-9]{64}',feature['source_inventory_sha256'])
    return bundle


def extract_package(archive,destination,proof,kind,platform_name):
    bundle=validate_proof(proof,kind,platform_name)
    assert archive.is_file() and not archive.is_symlink() and 0<archive.stat().st_size<=64*1024*1024
    assert file_sha(archive)==proof['archive_sha256']
    expected={bundle,bundle+'/bin',bundle+'/bin/decision-browser',bundle+'/LICENSE',bundle+'/THIRD_PARTY_NOTICES.md',
              bundle+'/README.md',bundle+'/manifest.json',bundle+'/SHA256SUMS'}
    with tarfile.open(archive,'r:gz') as package:
        members=package.getmembers();assert len(members)==8
        assert {item.name.rstrip('/') for item in members}==expected
        assert sum(item.size for item in members)<=96*1024*1024
        for item in members:
            path=PurePosixPath(item.name)
            assert not path.is_absolute() and '\\' not in item.name and '..' not in path.parts
            assert item.isfile() or item.isdir()
            assert not item.mode&0o7000 and 0<=item.size<=64*1024*1024
        def content(name):return package.extractfile(package.getmember(bundle+'/'+name)).read()
        assert json.loads(content('manifest.json'))==proof['bundle_manifest']
        binary=content('bin/decision-browser');assert sha(binary)==proof['binary_sha256']
        if platform_name=='macos':
            assert binary[:4]==b'\xcf\xfa\xed\xfe' and struct.unpack_from('<I',binary,4)[0]==0x0100000c
        else:
            assert binary[:6]==b'\x7fELF\x02\x01' and struct.unpack_from('<H',binary,18)[0]==62
        assert package.getmember(bundle+'/bin/decision-browser').mode&0o111
        assert content('SHA256SUMS').decode().splitlines()==[proof['binary_sha256']+'  bin/decision-browser']
        package.extractall(destination,filter='data')
    executable=destination/bundle/'bin/decision-browser'
    assert file_sha(executable)==proof['binary_sha256']
    return executable
