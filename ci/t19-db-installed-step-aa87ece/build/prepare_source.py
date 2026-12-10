"""Audited exact-base benchmark overlay; never mutates a checkout."""
import argparse
import difflib
import hashlib
import json
from pathlib import Path,PurePosixPath
import tarfile

HERE=Path(__file__).resolve().parent
SOURCE='818cff58f1db11a4ad80440168cd6987c4cea61c'
TREE='a83a674f10d9f9527a5e733b73ace7a9232b3787'
FEATURE='benchmark-step-limit'


def sha(data):return hashlib.sha256(data).hexdigest()


def prepare(archive,output,proof_path):
    assert archive.is_absolute() and archive.is_file() and not archive.is_symlink()
    assert output.is_absolute() and not output.exists() and not output.is_symlink()
    assert proof_path.is_absolute() and not proof_path.exists()
    original=json.loads((HERE/'original-source-files.json').read_bytes())
    output.mkdir(mode=0o700)
    with tarfile.open(archive,'r:*') as bundle:
        members=bundle.getmembers();assert len(members)<=2048 and sum(item.size for item in members)<=128*1024*1024
        names=set()
        for item in members:
            path=PurePosixPath(item.name);name=item.name.rstrip('/')
            assert not path.is_absolute() and '..' not in path.parts and '\\' not in name
            assert item.isfile() or item.isdir();assert name not in names;names.add(name)
        bundle.extractall(output,filter='data')
    before={str(p.relative_to(output)):sha(p.read_bytes()) for p in output.rglob('*') if p.is_file()}
    assert before==original,'not the exact frozen818cff5 source archive'
    patches=[]
    manifest=output/'Cargo.toml';old=manifest.read_text()
    assert '[features]' not in old and old.count('[dependencies]')==1
    new=old.replace('[dependencies]','[features]\ndefault = []\nbenchmark-step-limit = []\n\n[dependencies]',1)
    manifest.write_text(new);patches.extend(difflib.unified_diff(old.splitlines(keepends=True),new.splitlines(keepends=True),fromfile='818cff5/Cargo.toml',tofile='benchmark/Cargo.toml'))
    runner=output/'src/task_runner.rs';old=runner.read_text();new=old
    marker='    let mut counters = None;';assert new.count(marker)==1
    new=new.replace(marker,'    #[cfg(feature = "benchmark-step-limit")]\n    let mut benchmark_started_operations = BenchmarkStartedOperations::default();\n'+marker,1)
    seam='''                    budget.steps += 1;
                    unobserved_input = !matches!(selected.operation.as_str(), "wait" | "scroll");'''
    assert new.count(seam)==1
    reserve='''                    #[cfg(feature = "benchmark-step-limit")]
                    if benchmark_started_operations.reserve().is_err() {
                        exhausted.set("started_operations");
                        return reject("budget_limit");
                    }
'''
    new=new.replace(seam,reserve+seam,1)
    final='    outcome.timings = json!({"total":started.elapsed().as_secs_f64()});'
    assert new.count(final)==1
    summary='''    #[cfg(feature = "benchmark-step-limit")]
    {
        outcome.evidence.push(format!("benchmark:started_operations={}", benchmark_started_operations.started));
        outcome.evidence.push("benchmark:started_operations_limit=24".to_owned());
    }
'''
    new=new.replace(final,summary+final,1)
    # Directly affected strict evidence test retains exact feature-off behavior.
    assertion='''        assert_eq!(
            outcome.evidence,
            BudgetProgress::default().evidence("deadline")
        );'''
    assert new.count(assertion)==1
    expected='''        let mut expected = BudgetProgress::default().evidence("deadline");
        #[cfg(feature = "benchmark-step-limit")]
        expected.extend(["benchmark:started_operations=0".to_owned(), "benchmark:started_operations_limit=24".to_owned()]);
        assert_eq!(outcome.evidence, expected);'''
    # Avoid unused_mut warning when the optional feature is off.
    expected='''        #[allow(unused_mut)]
'''+expected
    new=new.replace(assertion,expected,1)
    new+='\n'+(HERE/'benchmark_gate.rs').read_text();runner.write_text(new)
    patches.extend(difflib.unified_diff(old.splitlines(keepends=True),new.splitlines(keepends=True),fromfile='818cff5/src/task_runner.rs',tofile='benchmark/src/task_runner.rs'))
    patch=''.join(patches);patch_path=proof_path.with_suffix('.patch');assert not patch_path.exists();patch_path.write_text(patch)
    after={str(p.relative_to(output)):sha(p.read_bytes()) for p in output.rglob('*') if p.is_file()}
    changed=sorted(name for name in original if before[name]!=after[name]);assert changed==['Cargo.toml','src/task_runner.rs']
    assert set(after)==set(before) and after['Cargo.lock']==before['Cargo.lock']
    # Exact seam order; the new refusal returns before the driver error/retry path.
    assert new.index('let admission = control.approve_step(scope.clone());')<new.index('let action_guard =')<new.index(reserve)<new.index(seam)
    assert new.index(reserve)<new.index('page.act_guarded_with_precondition(')<new.index('budget.steps -= 1;')
    proof={'status':'PREPARED_EXACT_OPT_IN_BENCHMARK_SOURCE','source_commit':SOURCE,'source_tree':TREE,
      'source_archive_sha256':sha(archive.read_bytes()),'original_file_count':len(original),'changed_files':changed,
      'original_source_files_sha256':sha((HERE/'original-source-files.json').read_bytes()),
      'original_cargo_lock_sha256':before['Cargo.lock'],'lock_unchanged':True,
      'original_modified_file_pins':{name:before[name] for name in changed},'patched_file_pins':{name:after[name] for name in changed},
      'patched_source_inventory_sha256':sha(json.dumps(after,sort_keys=True).encode()),
      'patch_sha256':sha(patch.encode()),'feature':{'name':FEATURE,'default':False},
      'evidence':['benchmark:started_operations=N','benchmark:started_operations_limit=24','budget:exhausted=started_operations'],
      'scope':'Separate benchmark preparation; base818cff5 identity plus the previously accepted explicit opt-in overlay. Integrated/product source, admissions and normal default behavior are unchanged.'}
    proof_path.write_text(json.dumps(proof,indent=2)+'\n');return proof


def main():
    parser=argparse.ArgumentParser()
    for name in ('source-archive','output','proof'):parser.add_argument('--'+name,type=Path,required=True)
    args=parser.parse_args();print(json.dumps(prepare(args.source_archive,args.output,args.proof),indent=2))


if __name__=='__main__':main()
