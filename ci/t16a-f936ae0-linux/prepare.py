"""Create a fresh source-bound Linux T16a environment and run effectless readiness."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import stat
import subprocess
import sys
import tarfile
import tomllib

SOURCE = "f936ae02488c2540cd3931f57ba6a176701bfa30"
TREE = "c5dbaafb63655e339c0dab0fecfec4a82d377547"
ARCHIVE_SHA = "48226d0211dc77eb5ba8f56d33a210128576e457def85a98a511d7077e0a9855"
BINARY_SHA = "056c1d258e62b3021da56f5fec37a4316bbdaf0387a0c4f59ce594fdc93bbf5f"
CODEX_SHA = "fa832e9d70ff4dd36ae29ac1fa3bfa58f37d4a54e5c0ebfa7b05829bdadf28b0"
NAMES = ["calendar", "hotel", "autocomplete", "consent", "delayed_menu", "below_fold", "article"]
ROOT = Path(__file__).resolve().parent


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def save(path, value):
    with path.open("x") as handle:
        json.dump(value, handle, indent=2)
        handle.write("\n")
    path.chmod(0o600)


def run(args, cwd, env, label):
    result = subprocess.run([str(a) for a in args], cwd=cwd, env=env, capture_output=True, timeout=90)
    (cwd/(label+".stdout")).write_bytes(result.stdout)
    (cwd/(label+".stderr")).write_bytes(result.stderr)
    assert result.returncode == 0, (label, result.returncode)
    return result


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--output", type=Path, required=True)
    p.add_argument("--product-archive", type=Path, required=True)
    p.add_argument("--codex", type=Path, required=True)
    p.add_argument("--chrome", type=Path, required=True)
    p.add_argument("--fixture-helper", type=Path, required=True)
    args = p.parse_args()
    assert platform.system()=="Linux" and platform.machine()=="x86_64"
    host_os = platform.freedesktop_os_release()
    assert (host_os["ID"],host_os["VERSION_ID"])==("ubuntu","22.04")
    archive,codex,chrome,helper=(v.resolve(strict=True) for v in (args.product_archive,args.codex,args.chrome,args.fixture_helper))
    assert sha(archive)==ARCHIVE_SHA and sha(codex)==CODEX_SHA
    out=args.output.resolve()
    assert not out.exists()
    out.mkdir(mode=0o700)
    for name in ["harness","fixture"]:
        shutil.copytree(ROOT/name,out/name)
    shutil.copyfile(ROOT/"frozen-sources.json",out/"frozen-sources.json")
    shutil.copyfile(helper,out/"harness/fixture-helper")
    (out/"harness/fixture-helper").chmod(0o700)
    assets=out/"assets"; assets.mkdir(mode=0o700)
    shutil.copyfile(archive,assets/archive.name)
    with tarfile.open(archive,"r:gz") as f:
        members=f.getmembers()
        assert 0<len(members)<=32 and sum(m.size for m in members)<40*1024*1024
        for m in members:
            rel=Path(m.name)
            assert not rel.is_absolute() and ".." not in rel.parts and (m.isfile() or m.isdir())
            if m.isdir(): (assets/rel).mkdir(mode=0o700,parents=True,exist_ok=True)
            else:
                dest=assets/rel; dest.parent.mkdir(parents=True,exist_ok=True)
                with dest.open("xb") as h: shutil.copyfileobj(f.extractfile(m),h)
                dest.chmod(0o700 if rel.name=="decision-browser" else 0o600)
    binary=assets/"decision-browser-0.4.0-x86_64-unknown-linux-gnu/bin/decision-browser"
    assert sha(binary)==BINARY_SHA
    shutil.copyfile(codex,assets/"codex")
    (assets/"codex").chmod(0o700)
    runtime={"status":"LINUX_NATIVE_INPUTS_BOUND","source_commit":SOURCE,"source_tree":TREE,
        "host":{"system":"Linux","machine":"x86_64","os_id":host_os["ID"],"os_version_id":host_os["VERSION_ID"]},
        "product_archive_sha256":ARCHIVE_SHA,"product_binary_sha256":BINARY_SHA,
        "codex_release":"openai/codex@rust-v0.175.0","codex_binary":str(assets/"codex"),
        "codex_binary_sha256":CODEX_SHA,"fixture_binary_sha256":sha(out/"harness/fixture-helper"),
        "fixture_build_sources_sha256":{str(p.relative_to(out/"fixture")):sha(p) for p in (out/"fixture").rglob("*") if p.is_file()},
        "chrome_binary":str(chrome),"chrome_binary_sha256":sha(chrome),
        "purpose":"Readiness only; human T16a remains pending"}
    save(out/"runtime-inputs.json",runtime)
    sys.path.insert(0,str(out/"harness"))
    import binding
    import native_install
    binding.verify_binding()
    registration=out/"isolated-registration"
    native_install.owned_directory(registration)
    proof=None
    app_server=None
    try:
        proof=native_install.provision(registration,binary,binding.codex_binary())
        import app_probe
        expected={tool["name"]:tool["inputSchema"] for tool in json.loads((out/"harness/source-tools.json").read_text())}
        app_server,_=app_probe.verify_app_server(binding.codex_binary(),registration/"project",native_install.env_for(registration),expected)
        assert app_server["app_server_methods"]==["initialize","initialized","thread/start","mcpServerStatus/list","mcpServer/tool/call"]
        save(out/"app-server-readiness.json",app_server)
    finally:
        if (registration/"project/.codex/config.toml").exists(): native_install.uninstall(registration,binary)
    assert proof is not None
    proof["private_registration_uninstalled"]=True
    save(out/"install-readiness.json",proof)
    config=tomllib.loads((registration/"uninstalled-config.toml").read_text())
    assert config["project_doc_max_bytes"]==65536 and "decision_browser" not in config.get("mcp_servers",{})
    env=native_install.env_for(registration)
    run([sys.executable,"-B",out/"harness/launch.py","--self-test","--output",out/"self-test"],out,env,"self-test")
    summary=json.loads((out/"self-test/summary.json").read_text())
    assert summary["status"]=="READINESS_ONLY" and summary["human_T16"]=="PENDING"
    assert [r["case"] for r in summary["cases"]]==NAMES
    for row in summary["cases"]:
        assert row["success"] and row["self_test"] and not row["native_human"]
        assert not row["codex_started"] and not row["mcp_started"] and row["target_effects"]==0
        case=out/"self-test"/row["case"]
        assert json.loads((case/"oracle.json").read_text())["observed"]==[]
        assert not (case/"mcp-stdio.jsonl").exists() and not (case/"terminal.txt").exists()
    rejected=subprocess.run([sys.executable,"-B",out/"harness/verify.py",out/"self-test"],
        cwd=out,env=env,capture_output=True,timeout=30)
    assert rejected.returncode!=0 and b"readiness cannot establish human acceptance" in rejected.stderr
    (out/"human-verifier-selftest-rejection.log").write_bytes(rejected.stdout+rejected.stderr)
    receipt={"status":"PASS_NATIVE_UBUNTU_T16A_READINESS_ONLY","source_commit":SOURCE,"source_tree":TREE,
        "host":runtime["host"],"product_archive_sha256":ARCHIVE_SHA,"product_binary_sha256":BINARY_SHA,
        "codex_version":proof["client_version"],"codex_binary_sha256":CODEX_SHA,
        "fixture_binary_sha256":runtime["fixture_binary_sha256"],"chrome_sha256":runtime["chrome_binary_sha256"],
        "self_test_cases":NAMES,"local_selector_http_calls":7,"fixture_effects":0,
        "chrome_starts":0,"mcp_task_starts":0,"mcp_server_starts":1,"tui_starts":0,
        "human_form_answers":0,"model_turns":0,"external_provider_calls":0,"paid_calls":0,
        "app_server_capabilities_verified":True,"private_install_and_registration_verified":True,"registration_uninstalled":True,
        "human_T16a":"PENDING","negative_controls":"STAGED_SEPARATELY_NOT_EXECUTED",
        "launcher_limits":["Human positive runs need a visible Linux terminal and explicit readiness.",
            "No browser start, form delivery or human continuation exercised during readiness.",
            "Negative human outcomes require their dedicated verifier, not the positive seven-case verifier."]}
    save(out/"readiness.json",receipt)
    print(json.dumps(receipt))


if __name__=="__main__":
    os.umask(0o077)
    main()
