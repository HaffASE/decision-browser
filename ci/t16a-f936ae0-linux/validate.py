"""Check the transport adds only pinned readiness files above exact f936ae0."""
import hashlib,json,os,subprocess
from pathlib import Path
ROOT=Path(__file__).resolve().parent
SOURCE="f936ae02488c2540cd3931f57ba6a176701bfa30"
TREE="c5dbaafb63655e339c0dab0fecfec4a82d377547"
BRANCH="codex/t16a-f936ae0-ubuntu-readiness-v2-20261212"
repo=Path(os.environ["GITHUB_WORKSPACE"])
def git(*args):return subprocess.check_output(["git",*args],cwd=repo,text=True).strip()
event=json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text())
assert os.environ["GITHUB_REPOSITORY"]=="HaffASE/decision-browser"
assert os.environ["GITHUB_REF"]=="refs/heads/"+BRANCH and os.environ["GITHUB_RUN_ATTEMPT"]=="1"
assert event["before"]=="0"*40 and event["after"]==os.environ["GITHUB_SHA"]==git("rev-parse","HEAD")
assert git("rev-list","--parents","-1","HEAD").split()==[os.environ["GITHUB_SHA"],SOURCE]
assert git("rev-parse","HEAD^1^{tree}")==TREE
pins=json.loads((ROOT/"payload-pins.json").read_text())
assert pins["source_commit"]==SOURCE and pins["source_tree"]==TREE
expected={**pins["files"],"ci/t16a-f936ae0-linux/payload-pins.json":None}
assert git("diff","--name-status",SOURCE,"HEAD").splitlines()==["A\t"+n for n in sorted(expected)]
for rel,digest in pins["files"].items():
 path=repo/rel
 assert not path.is_symlink() and hashlib.sha256(path.read_bytes()).hexdigest()==digest
git("diff","--check",SOURCE,"HEAD")
frozen=json.loads((ROOT/"frozen-sources.json").read_text())
assert frozen["source_commit"]==SOURCE and frozen["source_tree"]==TREE
for entry in frozen["files"]:
 raw=(ROOT/"fixture/frozen"/entry["path"]).read_bytes()
 assert hashlib.sha256(raw).hexdigest()==entry["sha256"]
 assert subprocess.check_output(["git","show",SOURCE+":"+entry["path"]],cwd=repo)==raw
assert (ROOT/"harness/source-tools.json").read_bytes()==subprocess.check_output(["git","show",SOURCE+":contracts/generated-tools.json"],cwd=repo)
print("PASS additive readiness transport, exact product source and all fixture/proof schemas")
