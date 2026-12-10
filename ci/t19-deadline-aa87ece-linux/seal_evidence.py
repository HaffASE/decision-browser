"""Early marker and first-failure evidence, retained even without native proof."""
import argparse
import json
import os
from pathlib import Path
from validate import EVIDENCE_NAME, SOURCE, TREE, handoff, sha, validate


def evidence_path(workspace):
    workspace=workspace.resolve(strict=True);root=workspace/EVIDENCE_NAME
    assert workspace.is_dir() and not root.is_symlink()
    return root


def initialize(workspace):
    root=evidence_path(workspace);root.mkdir(mode=0o700)
    value={'status':'STARTED_NATIVE_DEADLINE_PROOF_PENDING','source_commit':SOURCE,'source_tree':TREE,
           'evidence_path':str(root),'github_run_id':os.environ.get('GITHUB_RUN_ID'),'github_sha':os.environ.get('GITHUB_SHA')}
    (root/'run-started.json').write_text(json.dumps(value,indent=2)+'\n')
    print('T19_DEADLINE_EVIDENCE_STARTED '+str(root),flush=True)
    return root


def seal(workspace, code):
    root=evidence_path(workspace);assert root.is_dir()
    summary={'status':'INCOMPLETE_ORIGINAL_NATIVE_WIRE_CAP_PROOF','source_commit':SOURCE,'source_tree':TREE,
             'original_step_exit_code':code}
    try:
        assert code == 0, 'original_native_step_failed'
        started=json.loads((root/'run-started.json').read_bytes())
        assert started['evidence_path'] == str(root) and started['source_commit'] == SOURCE
        handoff(Path(__file__).resolve().parent)
        proof=validate(root)
        assert proof["complete"] is True, "native_wire_cap_cases_incomplete"
        assert json.loads((root/'verification.json').read_bytes()) == proof
        assert (root/'cases'/'decision-browser-attempts'/'mcp-messages.json').is_file()
        summary.update(status='VERIFIED_NATIVE_WIRE_CAP_PROOF_READY_FOR_UPLOAD',native_verification=proof)
    except Exception as error:
        summary['proof_error']=type(error).__name__+': '+str(error)
    files=[]
    for path in sorted(root.rglob('*')):
        assert not path.is_symlink()
        if path.is_file() and path.name not in ('evidence-status.json','SHA256SUMS'):
            assert path.stat().st_size < 64*1024*1024
            assert path.suffix not in ('.zip','.gz','.whl')
            files.append(path)
    summary['evidence_file_count']=len(files)+2
    status=root/'evidence-status.json';status.write_text(json.dumps(summary,indent=2)+'\n')
    (root/'SHA256SUMS').write_text(''.join(sha(p.read_bytes())+'  '+str(p.relative_to(root))+'\n' for p in sorted(files+[status])))
    print('T19_DEADLINE_EVIDENCE_FINAL '+json.dumps(summary),flush=True)
    return 0 if summary['status'].startswith('VERIFIED_') else 1


if __name__ == '__main__':
    parser=argparse.ArgumentParser();parser.add_argument('--workspace',type=Path,required=True)
    parser.add_argument('--initialize',action='store_true');parser.add_argument('--exit-code',type=int);args=parser.parse_args()
    if args.initialize: initialize(args.workspace)
    else: raise SystemExit(seal(args.workspace,args.exit_code))
