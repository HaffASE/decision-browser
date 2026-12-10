"""Keyless/offline artifact extraction and token-boundary regressions."""
import email.message
import hashlib
import io
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import urllib.error
import zipfile

import fetch_t17 as fetch


class Response(io.BytesIO):
    pass


class Fetch(unittest.TestCase):
    def fixture(self,root,bad_name=None):
        path=root/'fixture.zip';content=b'public pinned archive bytes'
        name='owned.tar.gz'
        with zipfile.ZipFile(path,'w') as archive:
            archive.writestr('inputs/'+name,content)
            archive.writestr(bad_name or 'unselected-private-frame-canary',b'never-copy-this-entry')
        return path,{name:(len(content),hashlib.sha256(content).hexdigest())}

    def test_extract_only_pins_no_blind_files_or_untrusted_metadata(self):
        with tempfile.TemporaryDirectory() as folder:
            root=Path(folder);archive,specs=self.fixture(root)
            with patch.object(fetch,'ZIP_SHA',fetch.sha(archive)),patch.object(fetch,'SPECS',specs):
                receipt=fetch.extract_zip(archive,root/'inputs')
            self.assertEqual(sorted(x.name for x in (root/'inputs').iterdir()),['owned.tar.gz','t17-inputs.json'])
            self.assertNotIn('never-copy',json.dumps(receipt))
            self.assertNotIn('unselected-private',json.dumps(receipt))
            self.assertTrue(all(x.stat().st_mode&0o077==0 for x in (root/'inputs').iterdir()))
            self.assertEqual((root/'inputs').stat().st_mode&0o077,0)

    def test_bad_digest_and_unsafe_zip_path_fail_before_output(self):
        with tempfile.TemporaryDirectory() as folder:
            root=Path(folder);archive,specs=self.fixture(root,'../escape')
            with self.assertRaises(AssertionError):fetch.extract_zip(archive,root/'inputs')
            self.assertFalse((root/'inputs').exists())
            with patch.object(fetch,'ZIP_SHA',fetch.sha(archive)),patch.object(fetch,'SPECS',specs):
                with self.assertRaises(AssertionError):fetch.extract_zip(archive,root/'inputs')
            self.assertFalse((root/'inputs').exists())

    def test_cross_host_token_never_forwarded_or_persisted(self):
        with tempfile.TemporaryDirectory() as folder:
            root=Path(folder);archive,_=self.fixture(root);content=archive.read_bytes()
            requests=[]
            class Opener:
                def open(self,request,timeout):
                    requests.append(request)
                    if len(requests)==1:
                        headers=email.message.Message();headers['Location']='https://productionresultssa1.blob.core.windows.net/owned?sig=redirect-canary'
                        raise urllib.error.HTTPError(fetch.API,302,'redirect',headers,None)
                    return Response(content)
            with patch.object(fetch,'ZIP_SHA',hashlib.sha256(content).hexdigest()):
                fetch.download('synthetic-token-canary',root/'download.zip',Opener())
            self.assertEqual(len(requests),2)
            self.assertEqual(requests[0].full_url,fetch.API)
            self.assertEqual(requests[0].get_header('Authorization'),'Bearer synthetic-token-canary')
            self.assertIsNone(requests[1].get_header('Authorization'))
            self.assertEqual((root/'download.zip').read_bytes(),content)
            self.assertNotIn(b'synthetic-token-canary',(root/'download.zip').read_bytes())
            self.assertNotIn(b'redirect-canary',(root/'download.zip').read_bytes())

    def test_no_arbitrary_redirect_or_retry(self):
        for value in ['http://productionresultssa1.blob.core.windows.net/x','https://evil.test/x',
                      'https://user:password@productionresultssa1.blob.core.windows.net/x',
                      'https://productionresultssa1.blob.core.windows.net.evil.test/x']:
            with self.assertRaises(AssertionError):fetch.validate_redirect(value)
        fetch.validate_redirect('https://productionresultssa1.blob.core.windows.net/x?sig=synthetic')

    def test_real_original_zip_when_explicit_local_fixture_is_present(self):
        path=os.environ.get('T17_LOCAL_ZIP')
        if not path:self.skipTest('Full original ZIP already checked by runtime fetch; optional local fixture absent')
        with tempfile.TemporaryDirectory() as folder:
            result=fetch.extract_zip(Path(path),Path(folder)/'inputs')
            self.assertEqual(result['official_zip_bytes'],38154478)
            self.assertEqual(set(result['selected_archives']),set(fetch.SPECS))


if __name__=='__main__':unittest.main()
