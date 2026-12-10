"""Frozen shared Jev package pins and strict requirement parser."""
import re

CHROME_SHA = "8ea845f35af88a28249d24ec69fd0822a9d1cba79a6f351ae4e26d16dab7e7cb"
WHEEL_SHA = "e16a07fe2a4fe74f377937658bf4ea2f00bb6fa10cfc10228578e7b60fecd1ed"
REQUIREMENTS_SHA = "9dbfe69596f35e8a65cb241cdbcf295c22b684964ce572f68b4280da28f78835"


def requirements(data):
    declarations = {}
    current = None
    for line in data.decode().splitlines():
        if not line:
            continue
        head = re.fullmatch(r"([A-Za-z0-9_-]+)==([A-Za-z0-9_.+-]+) \\", line)
        if head:
            name, version = head.groups()
            name = name.replace("_", "-").lower()
            assert name not in declarations
            declarations[name] = {"version": version, "sha256": []}
            current = name
            continue
        digest = re.fullmatch(r"    --hash=sha256:([a-f0-9]{64})(?: \\)?", line)
        assert digest and current is not None, "unpinned_requirement"
        declarations[current]["sha256"].append(digest.group(1))
    assert declarations and all(row["sha256"] for row in declarations.values())
    return declarations


LIMITS = {"max_steps":24,"max_provider_calls":12,"max_seconds":75,"max_input_bytes":131072}


def chrome_arguments(binary,profile):
    return [str(binary),'--headless=new','--remote-debugging-port=0','--remote-debugging-address=127.0.0.1','--user-data-dir='+str(profile),
            '--no-first-run','--no-default-browser-check','--disable-background-networking','--disable-component-update',
            '--disable-sync','--metrics-recording-only','--window-size=900,700','about:blank']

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
