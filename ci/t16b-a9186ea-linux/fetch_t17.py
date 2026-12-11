"""Fetch one official pre-existing T17 artifact; retain only pinned archive bytes."""
import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import stat
import tempfile
import urllib.error
import urllib.parse
import urllib.request
import zipfile

ARTIFACT_ID=16550731160
RUN_ID=48832389775
ZIP_SHA='d9fb1fb4f6d9e84408438500778d327f8c48ce973c1c51c84e48139e469a52e6'
API='https://api.github.com/repos/HaffASE/decision-browser/actions/artifacts/16550731160/zip'
MAX_ZIP=64*1024*1024
SPECS={
 'decision-browser-0.4.0-x86_64-unknown-linux-gnu.tar.gz':(2948855,'f56e60a028fa9732bba96913ab7612b88fc624afbc0a0de7a061e74328260fc0'),
 'decision-browser-product-matrix-a9186eac-x86_64-unknown-linux-gnu.tar.gz':(774419,'fcf447e9e964d81a68d4ce7a4b7cd50875ac899c2ef838c33338bf77dad02470')}


def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def save(path,value):
    with path.open('x') as handle:json.dump(value,handle,indent=2);handle.write('\n')
    path.chmod(0o600)


def validate_redirect(location):
    parsed=urllib.parse.urlsplit(location)
    assert parsed.scheme=='https' and parsed.username is None and parsed.password is None and parsed.port in (None,443)
    assert re.fullmatch(r'productionresults[a-z0-9]*\.blob\.core\.windows\.net',parsed.hostname or '')
    assert parsed.path and not parsed.fragment
    return location


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self,*_args,**_kwargs):return None


def download(token,path,opener=None):
    assert isinstance(token,str) and token and '\r' not in token and '\n' not in token
    opener=opener or urllib.request.build_opener(NoRedirect())
    request=urllib.request.Request(API,headers={'Authorization':'Bearer '+token,
        'Accept':'application/vnd.github+json','X-GitHub-Api-Version':'2022-11-28','User-Agent':'decision-browser-owned-keyless-qa'})
    try:
        response=opener.open(request,timeout=30)
    except urllib.error.HTTPError as error:
        assert error.code in (302,307)
        location=validate_redirect(error.headers.get('Location',''))
        error.close()
        # This second request has no Authorization or cookies; redirects remain disabled.
        response=opener.open(urllib.request.Request(location,headers={'User-Agent':'decision-browser-owned-keyless-qa'}),timeout=60)
    count=0;hasher=hashlib.sha256()
    with response, path.open('xb') as handle:
        path.chmod(0o600)
        while True:
            chunk=response.read(1024*1024)
            if not chunk:break
            count+=len(chunk);assert count<=MAX_ZIP
            hasher.update(chunk);handle.write(chunk)
    assert count>0 and hasher.hexdigest()==ZIP_SHA
    return count


def extract_zip(archive,output):
    assert archive.is_file() and not archive.is_symlink() and 0<archive.stat().st_size<=MAX_ZIP
    assert sha(archive)==ZIP_SHA
    with zipfile.ZipFile(archive) as source:
        members=source.infolist()
        assert 0<len(members)<=512 and len({item.filename for item in members})==len(members)
        assert sum(item.file_size for item in members)<=128*1024*1024
        for item in members:
            path=PurePosixPath(item.filename)
            assert path.parts and not path.is_absolute() and '..' not in path.parts and '\\' not in item.filename and '\x00' not in item.filename
            kind=stat.S_IFMT(item.external_attr>>16)
            assert kind in (0,stat.S_IFREG,stat.S_IFDIR) and item.file_size<=40*1024*1024
        output.mkdir(mode=0o700)
        inventory={}
        for name,(size,expected) in SPECS.items():
            member=source.getinfo('inputs/'+name)
            assert not member.is_dir() and member.file_size==size
            with source.open(member) as handle:content=handle.read(size+1)
            assert len(content)==size and hashlib.sha256(content).hexdigest()==expected
            target=output/name
            with target.open('xb') as handle:handle.write(content)
            target.chmod(0o600)
            inventory[name]={'bytes':size,'sha256':expected}
    receipt={'source_commit':'a9186eacd030a05df1454b109f681ff46ef59059','source_tree':'539667a1988382c7eca5328990063c5ec288cd3f','format':1,'status':'VERIFIED_EXACT_T17_INPUTS','github_run_id':RUN_ID,'artifact_id':ARTIFACT_ID,
        'official_zip_sha256':ZIP_SHA,'official_zip_bytes':archive.stat().st_size,'selected_archives':inventory,
        'raw_zip_retained':False,'authorization_or_redirect_data_saved':False}
    save(output/'t17-inputs.json',receipt)
    return receipt


def main():
    os.umask(0o077)
    parser=argparse.ArgumentParser();parser.add_argument('--output',required=True,type=Path);args=parser.parse_args()
    assert os.environ.get('GITHUB_REPOSITORY')=='HaffASE/decision-browser' and os.environ.get('GITHUB_ACTIONS')=='true'
    output=args.output.resolve();assert not output.exists()
    token=os.environ.get('GH_TOKEN');assert token
    with tempfile.TemporaryDirectory(prefix='owned-t17-download-',dir=output.parent) as scratch:
        archive=Path(scratch)/'official.zip'
        download(token,archive)
        extract_zip(archive,output)
    print('verified exact existing T17 input archives')


if __name__=='__main__':
    try:main()
    except Exception:raise SystemExit('official_t17_input_preparation_failed')
