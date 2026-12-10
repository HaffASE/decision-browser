"""DB-only input validation and passive read-only owned-profile observation."""
import hashlib
from http.client import HTTPConnection
import json
import math
import os
from pathlib import Path, PurePosixPath
import re
import struct
import subprocess
import tarfile
import time
from urllib.parse import urlsplit

SOURCE='aa87ece2878ded0b08362456d49e79d7a4ffd799'
TREE='7b18e392343d29fada3923189b6623b280e08cb1'
REF='refs/heads/codex/t19-macos-limits-aa87ece-keyless-20261210'
JOB='t19-shared-macos-arm64'
BUNDLE='decision-browser-0.4.0-aarch64-apple-darwin'
ARCHIVE=BUNDLE+'.tar.gz'
CHROME_VERSION='160.0.8195.19'
CHROME_SHA='8ea845f35af88a28249d24ec69fd0822a9d1cba79a6f351ae4e26d16dab7e7cb'
MODEL='t19-owned-shared-ready'
GOAL='Read the Ready status on the owned shared fixture. The status is already Ready.'
LIMITS={'max_steps':24,'max_provider_calls':12,'max_seconds':75,'max_input_bytes':131072}
TITLE='Owned shared fixture'


def sha(data):return hashlib.sha256(data).hexdigest()


def file_sha(path):
    with path.open('rb') as source:return hashlib.file_digest(source,'sha256').hexdigest()


def save(root,name,value):
    with (root/name).open('x') as output:json.dump(value,output,indent=2);output.write('\n')


def validate_build(candidate,proof_path):
    assert candidate.is_absolute() and proof_path.is_absolute()
    assert candidate.is_dir() and not candidate.is_symlink() and proof_path.is_file() and not proof_path.is_symlink()
    raw=proof_path.read_bytes();assert 0<len(raw)<=1024*1024
    proof=json.loads(raw)
    assert proof['status']=='PASS' and proof['source_commit']==SOURCE and proof['source_tree']==TREE
    assert proof['smoke_pass'] is True and proof['archive_filename']==ARCHIVE and proof['bundle_root']==BUNDLE
    assert proof['archive_members']==8 and proof['private_paths_absent'] is True
    for name in ('archive_sha256','binary_sha256'):assert re.fullmatch('[a-f0-9]{64}',proof[name])
    expected={'format':1,'version':'0.4.0','target':'aarch64-apple-darwin','platform':'darwin','arch':'arm64','file':'decision-browser','sha256':proof['binary_sha256']}
    assert proof['bundle_manifest']==expected
    archive=candidate/ARCHIVE
    assert archive.is_file() and not archive.is_symlink() and archive.resolve(strict=True).is_relative_to(candidate.resolve(strict=True))
    assert 0<archive.stat().st_size<=64*1024*1024 and file_sha(archive)==proof['archive_sha256']
    return proof,sha(raw),archive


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
        assert len(binary)>=32 and binary[:4]==b'\xcf\xfa\xed\xfe'
        assert struct.unpack_from('<I',binary,4)[0]==0x0100000c and struct.unpack_from('<I',binary,12)[0]==2
        assert package.getmember(BUNDLE+'/bin/decision-browser').mode & 0o111
        assert content('SHA256SUMS').decode().splitlines()==[proof['binary_sha256']+'  bin/decision-browser']
        package.extractall(destination,filter='data')
    binary=destination/BUNDLE/'bin/decision-browser';assert file_sha(binary)==proof['binary_sha256']
    return binary



def classify_observation(native,independent):
    """Preserve native stop semantics instead of treating every empty target as proof."""
    if native.get('bootstrap_error') is not None or not independent:
        return {'status':'INCOMPLETE_BOOTSTRAP_OR_CLEANUP','accepted_shared_cutoff':False}
    observed=native.get('observed') or {};error=observed.get('original_error')
    started=independent.get('started_monotonic_ns')
    if not isinstance(started,int) or not error:
        return {'status':'INCOMPLETE_NO_ORIGINAL_CUTOFF_OBSERVATION','accepted_shared_cutoff':False}
    elapsed=(error['monotonic_ns']-started)/1e9
    retained={'original_error_type':error['type'],'original_error_message':error['message'],'original_error_elapsed_seconds':elapsed,
              'native_client_disconnected_responses':[row['ordinal'] for row in independent.get('provider_http',[]) if row.get('client_write')=='client_disconnected']}
    accepted=any(event.get('accepted') for event in independent.get('deadline_events',[]))
    if elapsed<75.0 or accepted or observed.get('native_result') is not None:
        return dict(retained,status='INCOMPLETE_PREMATURE_NATIVE_TERMINAL_OR_ERROR',accepted_shared_cutoff=False)
    allowed=error['type']=='DeadlineElapsed' and error['message'].startswith('Original deadline elapsed during ')
    allowed=allowed or (error['type']=='TimeoutError' and error['message'].startswith('original ') and ' observation timeout ' in error['message'])
    return dict(retained,status='OBSERVED_COMMON_75_SECOND_CUTOFF' if allowed else 'INCOMPLETE_NATIVE_ERROR_AT_OR_AFTER_CUTOFF',accepted_shared_cutoff=allowed)
