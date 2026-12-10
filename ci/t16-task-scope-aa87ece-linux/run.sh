#!/usr/bin/env bash
set -euo pipefail

driver="$GITHUB_WORKSPACE/ci/t16-task-scope-aa87ece-linux"
input="$RUNNER_TEMP/t16-task-scope-aa87ece-input"
evidence="$GITHUB_WORKSPACE/t16-task-scope-evidence"
python -B "$driver/seal_evidence.py" --workspace "$GITHUB_WORKSPACE" --start-run
exec 3>&2
exec 2>"$evidence/runner.stderr"
finish() {
    original_status=$?
    trap - EXIT
    set +e
    python -B "$driver/seal_evidence.py" --workspace "$GITHUB_WORKSPACE" --exit-code "$original_status"
    seal_status=$?
    cat "$evidence/runner.stderr" >&3
    if [ "$original_status" -ne 0 ]; then exit "$original_status"; fi
    exit "$seal_status"
}
trap finish EXIT
python - "$evidence" <<'PY_HOST'
import json
import os
from pathlib import Path
import platform
import subprocess
import sys

event=json.loads(Path(os.environ['GITHUB_EVENT_PATH']).read_bytes())
assert os.environ['GITHUB_REPOSITORY']=='HaffASE/decision-browser'
assert os.environ['GITHUB_REF']=='refs/heads/codex/t16-task-scope-aa87ece-linux-keyless-20261210'
assert os.environ['GITHUB_JOB']=='t16-task-scope-linux-amd64'
assert os.environ['GITHUB_RUN_ATTEMPT']=='1' and event['before']=='0'*40
assert event['after']==os.environ['GITHUB_SHA']
assert subprocess.check_output(['git','rev-list','--parents','-n','1','HEAD'],text=True).split()==[os.environ['GITHUB_SHA'],'aa87ece2878ded0b08362456d49e79d7a4ffd799']
assert subprocess.check_output(['git','rev-parse','HEAD^1^{tree}'],text=True).strip()=='7b18e392343d29fada3923189b6623b280e08cb1'
assert platform.system()=='Linux' and platform.machine()=='x86_64'
release=platform.freedesktop_os_release()
assert (release['ID'],release['VERSION_ID'])==('ubuntu','22.04') and os.getuid()!=0
assert not os.environ.get('GH_TOKEN') and not os.environ.get('GITHUB_TOKEN')
assert not os.environ.get('T16_CASES'), 'full original batch only'
(Path(sys.argv[1])/'native-host.json').write_text(json.dumps({'system':platform.system(),'machine':platform.machine(),
    'ubuntu':release['VERSION_ID'],'uid':os.getuid(),'github_run_id':os.environ['GITHUB_RUN_ID'],
    'github_sha':os.environ['GITHUB_SHA'],'github_run_attempt':1},indent=2)+'\n')
PY_HOST
python -B "$driver/validate_inputs.py" > "$evidence/payload-validation.json"
cmp "$input/t17-inputs.json" "$evidence/t17-inputs.json"

codex_url='https://github.com/openai/codex/releases/download/rust-v0.175.0/codex-x86_64-unknown-linux-musl.tar.gz'
curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
    --retry 2 --max-time 130 --output "$RUNNER_TEMP/t16-task-scope-codex.tar.gz" "$codex_url"
python -B "$driver/extract_codex.py" "$RUNNER_TEMP/t16-task-scope-codex.tar.gz" "$RUNNER_TEMP/t16-task-scope-codex" "$evidence/codex-input.json"
export T16_CODEX="$RUNNER_TEMP/t16-task-scope-codex"
export T16_PRODUCT_ARCHIVE="$input/decision-browser-0.4.0-x86_64-unknown-linux-gnu.tar.gz"
export T16_FIXTURE="$input/fixture-helper"
export T16_FIXTURE_SHA='81224145b3f38d16bcaa72b379c3990653dc2b8989e3f0e849f7ffc9baeae7b0'
export T16_CHROME="$(command -v google-chrome || command -v google-chrome-stable || command -v chromium)"
export T16_SEVEN_EVIDENCE="$evidence/first-attempts"
export T16_SEVEN_SCRATCH="$(mktemp -d /tmp/d7.XXXXXX)"
python - "$evidence" <<'PY_RUNTIME'
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys

root=Path(sys.argv[1]); scratch=Path(os.environ['T16_SEVEN_SCRATCH']).resolve(strict=True)
assert scratch.parent==Path('/tmp').resolve() and scratch.name.startswith('d7.')
maximum=str(scratch/'i-xxxxxxxx'/'t'/'.org.chromium.Chromium.xxxxxx'/'SingletonSocket')
assert len(os.fsencode(maximum))<108
chrome=Path(os.environ['T16_CHROME']).resolve(strict=True)
(root/'chrome-input.json').write_text(json.dumps({'binary':str(chrome),'binary_sha256':hashlib.sha256(chrome.read_bytes()).hexdigest(),
    'actual_version':subprocess.check_output([str(chrome),'--version'],text=True).strip(),
    'scratch':str(scratch),'maximum_singleton_socket_bytes':len(os.fsencode(maximum))},indent=2)+'\n')
rows=subprocess.check_output(['ps','-ax','-o','pid=','-o','command='],text=True).splitlines()
foreign={row.split(None,1)[0]:hashlib.sha256(row.split(None,1)[1].encode()).hexdigest() for row in rows
    if any(Path(arg).name in {'chrome','google-chrome','google-chrome-stable','chromium','chromium-browser'} for arg in row.split()[1:2]) and ' --type=' not in row}
(root/'linux-preservation-before.json').write_text(json.dumps(foreign,sort_keys=True)+'\n')
PY_RUNTIME
set +e
python -B "$driver/seven-probe.py" > "$evidence/probe.stdout" 2> "$evidence/probe.stderr"
probe_status=$?
python - "$evidence" <<'PY_CLEANUP'
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys

root=Path(sys.argv[1]); scratch=Path(os.environ['T16_SEVEN_SCRATCH']).resolve(strict=True)
assert scratch.parent==Path('/tmp').resolve() and scratch.name.startswith('d7.')
remaining=sorted(str(p.relative_to(scratch)) for p in scratch.rglob('*'))
(root/'scratch-cleanup.json').write_text(json.dumps({'temporary_root':str(scratch),'remaining':remaining},indent=2)+'\n')
rows=subprocess.check_output(['ps','-ax','-o','pid=','-o','command='],text=True).splitlines()
foreign={row.split(None,1)[0]:hashlib.sha256(row.split(None,1)[1].encode()).hexdigest() for row in rows
    if any(Path(arg).name in {'chrome','google-chrome','google-chrome-stable','chromium','chromium-browser'} for arg in row.split()[1:2]) and ' --type=' not in row}
before=json.loads((root/'linux-preservation-before.json').read_bytes())
(root/'linux-preservation.json').write_text(json.dumps({'same':before==foreign,'before':before,'after':foreign},indent=2)+'\n')
assert before==foreign and remaining==[]
scratch.rmdir()
PY_CLEANUP
cleanup_status=$?
audit_status=1
if [ "$probe_status" -eq 0 ] && [ "$cleanup_status" -eq 0 ]; then
    python -B "$driver/audit-seven.py" > "$evidence/verification.json" 2> "$evidence/verification.stderr"
    audit_status=$?
fi
set -e
python - "$evidence" "$probe_status" "$cleanup_status" "$audit_status" <<'PY_STATUS'
import json
from pathlib import Path
import sys
(Path(sys.argv[1])/'command-status.json').write_text(json.dumps(dict(zip(('probe','cleanup','audit'),map(int,sys.argv[2:]))),indent=2)+'\n')
PY_STATUS
test "$probe_status" -eq 0
test "$cleanup_status" -eq 0
test "$audit_status" -eq 0
