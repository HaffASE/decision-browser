import base64
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import socket
import tempfile
import threading
import unittest
import zlib

OWN=Path(__file__).resolve().parent
spec=importlib.util.spec_from_file_location('passive',OWN/'passive.py')
passive=importlib.util.module_from_spec(spec)
spec.loader.exec_module(passive)
SCRIPT='fixed reviewed observation expression'
SCRIPT_SHA=passive.digest(SCRIPT.encode())
SESSION='session-raw-canary'
CONTEXT='context-raw-canary'
TARGET='target-raw-canary'
SECRET='never-save-page-model-or-header-data'


def frame(value,masked=True,final=True,opcode=1):
    payload=value if isinstance(value,bytes) else json.dumps(value).encode()
    length=len(payload)
    header=bytes([(0x80 if final else 0)|opcode,(0x80 if masked else 0)|(length if length<126 else 126 if length<65536 else 127)])
    if length>=126: header+=length.to_bytes(2 if length<65536 else 8,'big')
    if masked:
        mask=b'1234';header+=mask
        payload=bytes(value^mask[index%4] for index,value in enumerate(payload))
    return header+payload


class Protocol(unittest.TestCase):
    def setUp(self):
        self.observer=passive.Observer(SCRIPT_SHA)
        self.client=passive.Frames(True,lambda message:self.observer.client(1,message))
        self.server=passive.Frames(False,lambda message:self.observer.server(1,message))

    def command(self,identity,method,params,session=None):
        value={'id':identity,'method':method,'params':params}
        if session: value['sessionId']=session
        self.client.feed(frame(value))

    def reply(self,identity,result,session=None,error=False):
        value={'id':identity,'error' if error else 'result':result}
        if session: value['sessionId']=session
        self.server.feed(frame(value,False))

    def ownership(self):
        self.command(1,'Target.createBrowserContext',{})
        self.reply(1,{'browserContextId':CONTEXT})
        self.command(2,'Target.createTarget',{'url':'about:blank','browserContextId':CONTEXT})
        self.reply(2,{'targetId':TARGET})
        self.command(3,'Target.attachToTarget',{'targetId':TARGET,'flatten':True})
        self.reply(3,{'sessionId':SESSION})

    def snapshot(self):
        self.command(4,'Runtime.evaluate',{'expression':SCRIPT,'returnByValue':True},SESSION)
        value={'url':passive.START,'text':SECRET,'choices':[{'id':'e2','tag':'A','label':'Products','effect':{'href':passive.DESTINATION},'private':SECRET}],
               'oversized':False,'depthTruncated':False,'textTruncated':False}
        self.reply(4,{'result':{'value':value}},SESSION)

    def geometry(self):
        self.command(5,'Runtime.evaluate',{'expression':'globalThis.__matrixControlGeometry(globalThis.__matrixTarget("e2"))'},SESSION)
        self.reply(5,{'result':{'value':{'tag':'A','label':'Products','effect':{'href':passive.DESTINATION},'x':100,'y':40,'value':SECRET}}},SESSION)

    def mouse(self,kind,identity,ack=True,ack_session=SESSION,x=100):
        params={'type':kind,'x':x,'y':40,'button':'left','buttons':1 if kind=='mousePressed' else 0,'clickCount':1}
        self.command(identity,'Input.dispatchMouseEvent',params,SESSION)
        if ack: self.reply(identity,{},ack_session)

    def positive(self):
        self.ownership();self.snapshot();self.geometry()
        self.mouse('mouseMoved',6)
        self.mouse('mousePressed',7);self.mouse('mouseReleased',8)

    def test_initial_snapshot_plus_one_matching_acked_pair(self):
        self.positive()
        result=self.observer.result()
        self.assertTrue(result['observation_complete'])
        self.assertEqual(result['counts'],{'mouse_move':1,'mouse_press':1,'mouse_release':1,
            'mouse_press_acked':1,'mouse_release_acked':1,'other_input':0})
        self.assertIsNone(result['trusted_dom_click_event_count'])

    def test_payload_values_ids_and_urls_never_persist(self):
        self.positive()
        encoded=json.dumps(self.observer.result())
        for value in (SESSION,CONTEXT,TARGET,SECRET,passive.START,passive.DESTINATION,SCRIPT):
            self.assertNotIn(value,encoded)

    def test_missing_ack_remains_unknown(self):
        self.ownership();self.snapshot();self.geometry()
        self.mouse('mousePressed',7);self.mouse('mouseReleased',8,False)
        result=self.observer.result()
        self.assertFalse(result['observation_complete'])
        self.assertEqual(result['counts']['mouse_release_acked'],0)

    def test_wrong_session_ack_is_not_counted(self):
        self.ownership();self.snapshot();self.geometry()
        self.mouse('mousePressed',7,ack_session='unowned')
        self.mouse('mouseReleased',8)
        result=self.observer.result()
        self.assertFalse(result['observation_complete'])
        self.assertIn('ack_session_mismatch',result['parser_or_provenance_gaps'])

    def test_extra_input_or_second_click_disqualifies(self):
        self.positive()
        self.command(9,'Input.insertText',{'text':SECRET},SESSION)
        self.assertFalse(self.observer.result()['observation_complete'])
        self.mouse('mousePressed',10);self.mouse('mouseReleased',11)
        self.assertEqual(self.observer.result()['counts']['mouse_press'],2)

    def test_initial_snapshot_after_press_does_not_claim_initial_state(self):
        self.ownership();self.mouse('mousePressed',7)
        self.snapshot();self.geometry();self.mouse('mouseReleased',8)
        self.assertFalse(self.observer.result()['observation_complete'])
        self.assertFalse(self.observer.result()['initial_exact_start_seen'])

    def test_changed_coordinates_do_not_match_products_geometry(self):
        self.ownership();self.snapshot();self.geometry()
        self.mouse('mousePressed',7);self.mouse('mouseReleased',8,x=999)
        self.assertFalse(self.observer.result()['observation_complete'])

    def test_unowned_input_is_reported(self):
        self.command(1,'Input.dispatchMouseEvent',{'type':'mousePressed'},'other-session')
        self.assertIn('unowned_session_input',self.observer.result()['parser_or_provenance_gaps'])

    def test_same_session_destination_event_is_optional_corrob(self):
        self.positive()
        self.server.feed(frame({'method':'Page.frameNavigated','sessionId':SESSION,'params':{'frame':{'url':passive.DESTINATION}}},False))
        self.assertTrue(self.observer.result()['exact_destination_seen'])

    def test_fragmented_masked_and_server_frames_decode(self):
        values=[]
        decoder=passive.Frames(True,values.append)
        encoded=json.dumps({'id':1,'method':'x','params':{'safe':SECRET}}).encode()
        chunks=frame(encoded[:13],True,False)+frame(b'ping',True,True,9)+frame(encoded[13:],True,True,0)
        for index in range(0,len(chunks),3): decoder.feed(chunks[index:index+3])
        self.assertEqual(values,[json.loads(encoded)])
        decoded=[];server=passive.Frames(False,decoded.append)
        server.feed(frame({'id':1,'result':{}},False))
        self.assertEqual(decoded,[{'id':1,'result':{}}])

    def test_negotiated_deflate_preserves_context_and_fragmentation(self):
        messages=[]
        decoder=passive.Frames(False,messages.append,deflate=True)
        compressor=zlib.compressobj(wbits=-15)
        for value in ({'id':1,'result':{'sessionId':SESSION}}, {'id':2,'result':{'sessionId':SESSION}}):
            content=compressor.compress(json.dumps(value).encode())+compressor.flush(zlib.Z_SYNC_FLUSH)
            content=content[:-4]
            first=bytearray(frame(content[:3],False,False));first[0]|=0x40
            decoder.feed(bytes(first)+frame(content[3:],False,True,0))
        self.assertEqual(len(messages),2)
        self.assertEqual(messages[1]['result']['sessionId'],SESSION)

    def test_deflate_requires_negotiation_and_bounds_expansion(self):
        compressed=zlib.compressobj(wbits=-15)
        payload=compressed.compress(b' '*(passive.MAX_MESSAGE+1))+compressed.flush(zlib.Z_SYNC_FLUSH)
        encoded=bytearray(frame(payload[:-4],False));encoded[0]|=0x40
        with self.assertRaisesRegex(ValueError,'unsupported_frame_encoding'):
            passive.Frames(False,lambda message:None).feed(encoded)
        with self.assertRaisesRegex(ValueError,'message_size_limit'):
            passive.Frames(False,lambda message:None,deflate=True).feed(encoded)

    def test_decoder_rejects_oversize_before_payload_allocation(self):
        decoder=passive.Frames(True,lambda message:None)
        with self.assertRaisesRegex(ValueError,'frame_size_limit'):
            decoder.feed(b'\x81\xff'+(passive.MAX_MESSAGE+1).to_bytes(8,'big'))


class ByteForwarding(unittest.TestCase):
    def test_socketpair_handshake_frames_and_errors_are_unchanged(self):
        product,client=socket.socketpair();upstream,chrome=socket.socketpair()
        for sock in (product,client,upstream,chrome): self.addCleanup(sock.close);sock.settimeout(2)
        observer=passive.Observer(SCRIPT_SHA);stop=threading.Event();errors=[]
        path='/devtools/browser/owned-offline-token'
        def worker():
            try: passive.forward(client,upstream,observer,1,path,stop)
            except Exception as error: errors.append(type(error).__name__)
        thread=threading.Thread(target=worker);thread.start()
        opening=(f'GET {path} HTTP/1.1\r\nHost: 127.0.0.1:12345\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n').encode()
        product.sendall(opening)
        self.assertEqual(chrome.recv(16384),opening)
        response=b'HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n\r\n'
        chrome.sendall(response)
        self.assertEqual(product.recv(16384),response)
        sent=frame({'id':1,'method':'Browser.getVersion','params':{}})
        product.sendall(sent);self.assertEqual(chrome.recv(16384),sent)
        original_error=frame({'id':1,'error':{'code':-32602,'message':'original untouched response '+SECRET}},False)
        chrome.sendall(original_error);self.assertEqual(product.recv(16384),original_error)
        # Unsupported binary data remains byte-identical on the wire and marks observation incomplete.
        binary=frame(b'opaque original data',True,True,2)
        product.sendall(binary);self.assertEqual(chrome.recv(16384),binary)
        product.close();thread.join(3);stop.set()
        self.assertFalse(thread.is_alive());self.assertEqual(errors,[])
        result=observer.result()
        self.assertFalse(result['observation_complete'])
        self.assertIn('protocol_decoder_incomplete',result['parser_or_provenance_gaps'])
        self.assertNotIn(SECRET,json.dumps(result))

    def test_only_product_pid_private_unused_profile_is_allowed(self):
        with tempfile.TemporaryDirectory(prefix='passive-profile-') as folder:
            profile=Path(folder).resolve()/'decision-browser-rust-cdp-123-999'
            profile.mkdir(mode=0o700)
            args=['--headless=new','--remote-debugging-address=127.0.0.1','--remote-debugging-port=0',f'--user-data-dir={profile}','about:blank']
            self.assertEqual(passive.validate_launch(args,123),profile)
            with self.assertRaisesRegex(ValueError,'profile_owner_pid_mismatch'): passive.validate_launch(args,124)
            with self.assertRaisesRegex(ValueError,'unexpected_chrome_arguments'): passive.validate_launch(args[:-1]+['--no-sandbox','about:blank'],123)
            (profile/'DevToolsActivePort').write_text('not used')
            with self.assertRaisesRegex(ValueError,'profile_already_in_use'): passive.validate_launch(args,123)


if __name__=='__main__':
    unittest.main()
