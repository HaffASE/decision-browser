#!/usr/bin/env bash
set -euo pipefail
driver="$GITHUB_WORKSPACE/ci/t16a-f936ae0-linux"
evidence="$RUNNER_TEMP/t16a-f936ae0-evidence"
mkdir "$evidence"
test "$(uname -m)" = x86_64
test -z "${GH_TOKEN:-}"
test -z "${GITHUB_TOKEN:-}"
codex_url='https://github.com/openai/codex/releases/download/rust-v0.175.0/codex-x86_64-unknown-linux-musl.tar.gz'
curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
  --retry 2 --max-time 130 --output "$RUNNER_TEMP/t16a-codex.tar.gz" "$codex_url"
python - "$RUNNER_TEMP/t16a-codex.tar.gz" "$RUNNER_TEMP/t16a-codex" "$evidence/codex-input.json" <<'PY'
import hashlib,json,sys,tarfile
from pathlib import Path
p,output,receipt=map(Path,sys.argv[1:])
assert p.stat().st_size==117338284
digest=hashlib.sha256(p.read_bytes()).hexdigest()
assert digest=="9ed2110b4f0a2792faa7ee5a6bec2c56c14204470affbdef0f03c4c184299c42"
with tarfile.open(p) as archive:
 items=archive.getmembers()
 assert 0<len(items)<=8
 for item in items:
  rel=Path(item.name)
  assert not rel.is_absolute() and ".." not in rel.parts and (item.isfile() or item.isdir())
 binary,=[m for m in items if m.isfile() and Path(m.name).name in ("codex","codex-x86_64-unknown-linux-musl")]
 data=archive.extractfile(binary).read()
 assert hashlib.sha256(data).hexdigest()=="fa832e9d70ff4dd36ae29ac1fa3bfa58f37d4a54e5c0ebfa7b05829bdadf28b0"
 output.write_bytes(data);output.chmod(0o700)
receipt.write_text(json.dumps({"archive_sha256":digest,"binary_sha256":hashlib.sha256(data).hexdigest(),"release":"openai/codex@rust-v0.175.0"},indent=2)+"\n")
PY
rustup toolchain install 1.100.0 --profile minimal
cargo +1.100.0 build --locked --manifest-path "$driver/fixture/Cargo.toml" \
  --target-dir "$RUNNER_TEMP/t16a-f936ae0-target" \
  > "$evidence/fixture-build.log" 2>&1
chrome="$(command -v google-chrome || command -v google-chrome-stable || command -v chromium)"
"$chrome" --version > "$evidence/chrome-version.txt"
python -B "$driver/prepare.py" \
  --output "$RUNNER_TEMP/t16a-f936ae0-runtime" \
  --product-archive "$RUNNER_TEMP/t16a-f936ae0-input/decision-browser-0.4.0-x86_64-unknown-linux-gnu.tar.gz" \
  --codex "$RUNNER_TEMP/t16a-codex" \
  --fixture-helper "$RUNNER_TEMP/t16a-f936ae0-target/debug/human-t16-818cff5-fixture" \
  --chrome "$chrome" > "$evidence/prepare.stdout" 2> "$evidence/prepare.stderr"
python - "$RUNNER_TEMP/t16a-f936ae0-runtime" "$evidence" <<'PY'
import hashlib,json,os,shutil,sys
from pathlib import Path
root,out=map(Path,sys.argv[1:])
for p in root.rglob("*"):
 if not p.is_file() or p.is_symlink():continue
 rel=p.relative_to(root)
 if rel.parts[0] not in ["self-test","harness","fixture"] and p.name not in {
  "readiness.json","runtime-inputs.json","install-readiness.json","app-server-readiness.json","human-verifier-selftest-rejection.log",
  "self-test.stdout","self-test.stderr","frozen-sources.json","registered-binary-witness","installed-config.toml",
  "uninstalled-config.toml","install-binding.json","codex-version.stdout","codex-version.stderr","codex-inventory.stdout","codex-inventory.stderr",
  "install.stdout","install.stderr","uninstall.stdout","uninstall.stderr"}:continue
 target=out/"packet"/rel;target.parent.mkdir(parents=True,exist_ok=True);shutil.copyfile(p,target)
save={"github_run_id":int(os.environ["GITHUB_RUN_ID"]),"ci_commit":os.environ["GITHUB_SHA"],
 "github_ref":os.environ["GITHUB_REF"],"github_run_attempt":int(os.environ["GITHUB_RUN_ATTEMPT"]),
 "source_commit":"f936ae02488c2540cd3931f57ba6a176701bfa30","source_tree":"c5dbaafb63655e339c0dab0fecfec4a82d377547",
 "secrets_forwarded":False,"paid_calls":0,"model_turns":0,"human_T16a":"PENDING",
 "retention":"Source, helper and results retained. Codex executable, runtime project/state/home and Chrome are not retained."}
(out/"execution.json").write_text(json.dumps(save,indent=2)+"\n")
PY
python -B "$driver/chrome_smoke.py" --chrome "$chrome" --output "$evidence/chrome" > "$evidence/chrome-smoke.stdout" 2> "$evidence/chrome-smoke.stderr"
python - "$evidence" <<'PY'
import hashlib,sys
from pathlib import Path
out=Path(sys.argv[1])
files=sorted(f for f in out.rglob("*") if f.is_file())
(out/"SHA256SUMS").write_text("".join(hashlib.sha256(f.read_bytes()).hexdigest()+"  "+str(f.relative_to(out))+"\n" for f in files))
PY
