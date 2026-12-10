"""Retained affirmative Ubuntu wire proof, parameterized for same-run macOS build hashes."""
import hashlib
import json
import math
from pathlib import Path
import re

LIMITS={'max_steps':24,'max_provider_calls':12,'max_seconds':75,'max_input_bytes':131072}

def read(path):
    assert path.is_file() and not path.is_symlink() and path.resolve(strict=True)==path.absolute()
    assert path.stat().st_size<=8*1024*1024
    return json.loads(path.read_bytes())

def sha(data): return hashlib.sha256(data).hexdigest()

def chrome_arguments(binary,profile):
    return [str(binary),'--headless=new','--remote-debugging-port=0','--remote-debugging-address=127.0.0.1','--user-data-dir='+str(profile),
            '--no-first-run','--no-default-browser-check','--disable-background-networking','--disable-component-update',
            '--disable-sync','--metrics-recording-only','--window-size=900,700','about:blank']

def replay_wire(root,wire):
    """Replay each exact complete raw body against a fresh original meter."""
    from wire_limiter import Limits,LoopbackMeter
    from wire_cap_case import offered_response, MODEL, GOAL
    assert wire['limits']=={'attempts':12,'request_bytes':131072,'seconds':75.0}
    assert wire['required_native_configuration']=={'steps':24,'decisions':12,'seconds':75}
    assert wire['fixture_posts']==wire['errors']==[]
    if wire['gate'] is None:
        assert wire['provider_http']==[]
        return {'meter_started':False,'incoming_requests':0,'incoming_request_bytes':0,'admitted_model_handler_requests':0,
                'admitted_model_handler_bytes':0,'denied_outcomes':[],'all_http_200':False,'responses':[]}
    assert isinstance(wire['started_at'],(int,float))
    elapsed=[0.0];meter=LoopbackMeter(Limits(12,131072,75.0),0.0,clock=lambda:elapsed[0]);summaries=[];seen=set()
    for index,row in enumerate(wire['provider_http'],1):
        assert row['ordinal']==index
        raw=(root/('provider-request-'+str(index)+'.json')).read_bytes()
        assert sha(raw)==row['body_sha256'] and len(raw)==row['body_bytes']
        payload=json.loads(raw)
        assert payload['model']==MODEL and payload['state']['goal']==GOAL
        assert row['before']==meter.snapshot()
        original_elapsed=row['reservation']['elapsed_seconds']
        assert math.isfinite(original_elapsed) and original_elapsed>=elapsed[0]
        elapsed[0]=original_elapsed
        expected=meter.reserve(len(raw));assert expected==row['reservation'] and row['after']==meter.snapshot()
        outcome=expected['outcome'];admitted=outcome=='admitted'
        assert row['handler_called'] is admitted
        response=(root/('provider-response-'+str(index)+'.json')).read_bytes()
        assert sha(response)==row['response_sha256'] and len(response)==row['response_bytes']
        decoded=json.loads(response)
        if not admitted:
            assert row['http_status']==409 and decoded=={'error':outcome}
        elif wire['engine']=='jev' and wire['mode']=='attempts' and sha(raw) not in seen:
            seen.add(sha(raw));assert row['http_status']==503 and decoded=={'error':'owned transient diagnostic'}
        else:
            assert row['http_status']==200 and decoded==offered_response(wire['engine'],payload)
        assert type(row['client_write']) is bool and row['finished_monotonic_ns']>=row['ready_monotonic_ns']
        summaries.append({'ordinal':index,'request_bytes':len(raw),'request_sha256':sha(raw),'http_status':row['http_status'],
                         'outcome':outcome,'handler_called':admitted,'client_write':row['client_write']})
    assert wire['gate']==meter.snapshot()
    final=meter.snapshot();assert final['admitted_model_handler_requests']<=12 and final['admitted_model_handler_bytes']<=131072
    return dict(final,meter_started=True,denied_outcomes=[row['reservation']['outcome'] for row in wire['provider_http'] if row['reservation']['outcome']!='admitted'],
                all_http_200=bool(summaries) and all(row['http_status']==200 and row['client_write'] is True for row in wire['provider_http']),responses=summaries)

def classify_native(native,wire,metrics):
    """No native cap is inferred merely from an early stop or absence of overflow."""
    mode=native['mode'];expected='attempt_limit' if mode=='attempts' else 'byte_limit'
    observed=native.get('observed') or {};denials=metrics.get('denied_outcomes',[])
    base={'requested_shared_limit':mode,'expected_denial':expected,'shared_denial_exercised':expected in denials,
          'actual_denied_outcomes':denials,'native_cap_observed':False,'physical_dispatch_or_step_equivalence_proven':False}
    if native.get('bootstrap_error') is not None:
        return dict(base,status='INCOMPLETE_NATIVE_BOOTSTRAP_OR_CLEANUP',complete=False)
    if metrics.get('meter_started') is not True:
        return dict(base,status='INCOMPLETE_ORIGINAL_METER_NOT_STARTED',complete=False)
    if not observed.get('native_returned') or observed.get('wrapper_error') is not None:
        return dict(base,status='INCOMPLETE_ORIGINAL_NATIVE_OUTCOME',complete=False,original_error=observed.get('wrapper_error'))
    if expected in denials:
        return dict(base,status='PASS_SHARED_GATE_DENIAL_OBSERVED',complete=True)
    if native['engine']=='decision-browser' and not denials:
        original=observed.get('native_result') or {};result=original.get('result') or {};usage=result.get('usage') or {}
        evidence=result.get('evidence') or [];limit=None
        if result.get('terminal')=='limit_exceeded' and result.get('reason')=='budget_limit' and original.get('pending_proposal') is None:
            calls=usage.get('calls');inputs=usage.get('input_bytes');steps=usage.get('steps')
            typed=all(type(value) is int for value in (calls,inputs,steps))
            raw_ok=metrics['incoming_requests']==metrics['admitted_model_handler_requests'] and metrics.get('all_http_200') is True
            # A pre-transport input refusal may legitimately have zero actual HTTP bodies.
            zero_raw=metrics['incoming_requests']==0 and metrics['admitted_model_handler_bytes']==0
            if typed and 0<=steps<=24 and 0<=inputs<=131072 and inputs==metrics['admitted_model_handler_bytes']:
                if ('budget:exhausted=provider_calls' in evidence or 'budget:exhausted=steps+provider_calls' in evidence) and calls==12 and metrics['incoming_requests']==12 and raw_ok:
                    limit='provider_calls'
                if 'budget:exhausted=input_bytes' in evidence and calls==metrics['incoming_requests']+1 and calls<=12 and (raw_ok or zero_raw):
                    limit='input_bytes'
        if limit:
            return dict(base,status='PASS_NATIVE_CAP_OBSERVED_SHARED_DENIAL_UNEXERCISED',complete=True,native_cap_observed=True,
                        actual_native_limit=limit,native_original_terminal=result,scope='Native guard observed; requested shared overflow was not exercised.')
    return dict(base,status='INCOMPLETE_EXPECTED_SHARED_DENIAL_NOT_OBSERVED',complete=False,native_original_result=observed.get('native_result'))

def validate_case(root,engine,mode,installed_sha,chrome_sha):
    native=read(root/'native-case.json');wire=read(root/'independent-case.json')
    assert wire==read(root/'wire-cap-case.json')
    assert native['engine']==engine and native['mode']==mode and native['native_attempts']==1
    assert native['product_configured_limits']==LIMITS and native['physical_dispatch_or_step_equivalence_proven'] is False
    assert native['external_provider_calls']==native['paid_calls']==native['scored_t19_trials']==0
    assert wire['engine']==('db' if engine=='decision-browser' else 'jev') and wire['mode']==mode
    assert wire['cleanup']['listener_closed'] and wire['cleanup']['handlers_joined']
    metrics=replay_wire(root,wire)
    classification=classify_native(native,wire,metrics)
    observed=native.get('observed') or {}
    if metrics['meter_started']:
        assert observed.get('original_start')==wire['started_at']
        first='start_task' if engine=='decision-browser' else 'browser_open'
        outputs=observed['native_outputs'];assert outputs and outputs[0]['tool']==first
        assert outputs[0]['sent_monotonic_ns']>=int(wire['started_at']*1e9)
        assert all(row['elapsed_seconds']<75 for row in outputs)
        assert observed['methods'].count(first)==1
    cleanup_ok=not native['profiles_remaining'] and not native['owned_processes_remaining']
    if engine=='decision-browser' and observed:
        cleanup_ok=cleanup_ok and observed['registration_uninstalled'] is True
        installed=read(root/'installed.json');assert installed['installed_sha256']==installed_sha and installed['launched_registered_command'] is True
        assert installed['registration']['args']==['serve','--admission','task_scope']
        request=read(root/'request.json');assert request['limits']==LIMITS and request['mode']=='isolated'
        browser=read(root/'browser-observation.json');assert browser['processes'] and all(row['executable_sha256']==chrome_sha for row in browser['processes'])
        assert browser['cdp_version']['Browser']=='Chrome/160.0.8195.19'
    elif engine=='jev-ra' and observed:
        assert observed['viewport_configuration']=={'JEV_RA_VIEWPORT':'900x557','scope':'mcp_child_only'}
        assert read(root/'browser-version.json')['Browser']=='Chrome/160.0.8195.19'
        chrome,=[row for row in native['processes'] if row['role']=='chrome']
        assert chrome['command']==chrome_arguments(chrome['command'][0],Path(chrome['command'][4].split('=',1)[1]))
    if not cleanup_ok:classification=dict(classification,status='INCOMPLETE_OWNED_CLEANUP',complete=False)
    return {'engine':engine,'mode':mode,'classification':classification,'meter':metrics,'fixture_gets':wire['fixture_gets'],
            'native_original_observation':observed,'no_actual_dispatch_or_step_equivalence_claim':True}
