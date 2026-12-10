"""Run original standard-form controls against an isolated installed Linux package."""
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import platform
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parent
SOURCE = "aa87ece2878ded0b08362456d49e79d7a4ffd799"
TREE = "7b18e392343d29fada3923189b6623b280e08cb1"
BUNDLE = "decision-browser-0.4.0-x86_64-unknown-linux-gnu"
ARCHIVE_SHA = "9814068cc83f7098362b94ee9b5dcfe1bebfccbdabba0ca8c64e01f5cc6c9005"
BINARY_SHA = "6bead67b8636ad274cd43b6a3f8deef4e67c6112449b37741bced9cff9727bdf"
CASES = ("calendar", "hotel", "autocomplete", "consent", "delayed_menu", "below_fold", "article")
JOB = "standard-form-linux-amd64"
SOCKET_SUFFIX = "/com.google.Chrome.XXXXXX/SingletonSocket"


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def save(name, value):
    with (ROOT / name).open("x") as output:
        json.dump(value, output, indent=2)
        output.write("\n")


def command(argv, cwd, env, timeout=180):
    result = subprocess.run([str(arg) for arg in argv], cwd=cwd, env=env,
                            capture_output=True, text=True, timeout=timeout)
    return {"command": [str(arg) for arg in argv], "exit_code": result.returncode,
            "stdout": result.stdout, "stderr": result.stderr}


def extract_package(archive, scratch):
    assert archive.is_file() and not archive.is_symlink() and sha(archive) == ARCHIVE_SHA
    with tarfile.open(archive, "r:gz") as bundle:
        members = bundle.getmembers()
        assert 0 < len(members) < 64
        assert len({member.name for member in members}) == len(members)
        assert sum(member.size for member in members) < 64 * 1024 * 1024
        for member in members:
            path = PurePosixPath(member.name)
            assert path.parts and path.parts[0] == BUNDLE
            assert not path.is_absolute() and ".." not in path.parts and "\\" not in member.name
            assert member.isfile() or member.isdir()
        bundle.extractall(scratch, filter="data")
    bootstrap = scratch / BUNDLE / "bin/decision-browser"
    assert bootstrap.is_file() and not bootstrap.is_symlink() and sha(bootstrap) == BINARY_SHA
    return bootstrap


def create_scratch(env):
    assert env["GITHUB_JOB"] == JOB and env["GITHUB_RUN_ATTEMPT"] == "1"
    assert env["GITHUB_REPOSITORY"] == "HaffASE/decision-browser"
    assert env["GITHUB_REF"] == "refs/heads/codex/standard-form-aa87ece-linux-keyless-20261210"
    assert env["GITHUB_RUN_ID"].isdigit() and len(env["GITHUB_SHA"]) == 40
    root = Path(tempfile.mkdtemp(prefix="dbsf.", dir="/tmp"))
    root.chmod(0o700)
    info = root.lstat()
    assert root.parent == Path("/tmp") and not root.is_symlink()
    assert stat.S_IMODE(info.st_mode) == 0o700 and info.st_uid == os.getuid()
    owner = {
        "github_run_id": int(env["GITHUB_RUN_ID"]), "github_run_attempt": 1,
        "github_sha": env["GITHUB_SHA"], "github_job": JOB,
        "source_commit": SOURCE, "scratch": str(root),
        "owner_uid": info.st_uid, "device": info.st_dev, "inode": info.st_ino,
    }
    marker = root / ".job-owner.json"
    with marker.open("x") as output:
        json.dump(owner, output, indent=2)
        output.write("\n")
    marker.chmod(0o600)
    owner["marker_sha256"] = sha(marker)
    maximum = max(len((str(root / "runtime" / case) + SOCKET_SUFFIX).encode()) for case in CASES)
    assert maximum <= 107
    owner["chrome_singleton_socket_max_bytes"] = maximum
    return root, owner


def remove_owned_scratch(root, owner):
    assert root.parent == Path("/tmp") and root.name.startswith("dbsf.")
    info = root.lstat()
    assert not root.is_symlink() and info.st_uid == owner["owner_uid"] == os.getuid()
    assert (info.st_dev, info.st_ino) == (owner["device"], owner["inode"])
    assert sha(root / ".job-owner.json") == owner["marker_sha256"]
    marker = json.loads((root / ".job-owner.json").read_bytes())
    assert all(marker[key] == owner[key] for key in marker)
    assert not list((root / "runtime").rglob("decision-browser-rust-cdp-*"))
    commands = subprocess.check_output(["ps", "-ax", "-o", "pid=", "-o", "args="], text=True, timeout=10)
    remaining = [line.strip() for line in commands.splitlines() if str(root) in line]
    assert remaining == [], "owned scratch still referenced by a live process"
    shutil.rmtree(root)
    assert not root.exists()


def main():
    assert platform.system() == "Linux" and platform.machine() == "x86_64"
    runner_temp = Path(os.environ["RUNNER_TEMP"]).resolve(strict=True)
    assert ROOT == runner_temp / "standard-form-aa87ece-evidence"
    assert not os.environ.get("GH_TOKEN") and not os.environ.get("GITHUB_TOKEN")
    workspace = Path(os.environ["GITHUB_WORKSPACE"]).resolve(strict=True)
    source = subprocess.check_output(["git", "rev-parse", "HEAD^1"], cwd=workspace, text=True).strip()
    assert source == SOURCE
    assert subprocess.check_output(["git", "rev-parse", source + "^{tree}"], cwd=workspace, text=True).strip() == TREE
    inputs = runner_temp / "standard-form-aa87ece-input"
    archive = inputs / (BUNDLE + ".tar.gz")
    scratch, ownership = create_scratch(os.environ)
    save("scratch-ownership.json", ownership)
    harness = runner_temp / "standard-form-aa87ece-target/debug/standard-form-control"
    assert harness.is_file() and not harness.is_symlink()
    assets = ROOT / "assets"
    assets.mkdir()
    shutil.copyfile(harness, assets / harness.name)
    (assets / harness.name).chmod(0o700)
    project = scratch / "project with spaces"
    isolated_home = scratch / "isolated-home"
    state = scratch / "codex-state"
    runtime = scratch / "runtime"
    temporary = scratch / "install-tmp"
    for directory in (project, isolated_home, state, runtime, temporary):
        directory.mkdir(mode=0o700)
    chrome = Path(os.environ["STANDARD_FORM_CHROME"]).resolve(strict=True)
    assert chrome.is_file()
    environment = {key: os.environ[key] for key in ("PATH", "LANG", "TERM", "RUNNER_TEMP") if key in os.environ}
    environment.update(HOME=str(isolated_home), CODEX_HOME=str(state), TMPDIR=str(temporary),
                       DECISION_BROWSER_CONFIG_FILE=str(scratch / "absent-provider-profile.json"))
    environment["STANDARD_FORM_PRIVATE_ROOT"] = str(scratch)
    environment["STANDARD_FORM_OWNER_SHA256"] = ownership["marker_sha256"]
    subprocess.run(["git", "init", "--quiet"], cwd=project, env=environment, check=True)
    (project / ".codex").mkdir()
    registration = project / ".codex/config.toml"
    registration.write_text("project_doc_max_bytes = 65536\n")
    bootstrap = extract_package(archive, scratch)
    install = command([bootstrap, "install", "codex", "--project", project,
                       "--admission", "standard_form", "--json"], project, environment)
    save("install.json", install)
    assert install["exit_code"] == 0
    record = tomllib.loads(registration.read_text())["mcp_servers"]["decision_browser"]
    binary = Path(record["command"]).resolve(strict=True)
    assert binary.is_relative_to(scratch) and sha(binary) == BINARY_SHA
    assert record["args"] == ["serve", "--admission", "standard_form"]
    save("registered-candidate.json", {
        "source_commit": SOURCE, "source_tree": TREE, "archive_sha256": ARCHIVE_SHA,
        "registered_binary_sha256": sha(binary), "registration": record,
        "registered_args_used_by_harness": record["args"], "package_install": True,
        "uses_Codex_App_Server": False, "answer_source": "AUTOMATED_FIXTURE_CONSENT",
        "paid_calls": 0, "external_provider_calls": 0, "model_turns_started": 0,
        "native_human_acceptance": False,
    })
    outcome = None
    try:
        outcome = command([sys.executable, "-B", ROOT / "driver.py", "--binary", binary,
                           "--harness", assets / harness.name,
                           "--fixtures", ROOT / "harness/frozen/fixtures", "--chrome", chrome,
                           "--output", ROOT / "first-attempts", "--revision", SOURCE,
                           "--runtime-root", runtime, "--workers", "1", "--cases", *CASES,
                           "--arms", "standard_approve"], project, environment, timeout=800)
        save("execution.json", outcome)
    finally:
        uninstall = command([bootstrap, "uninstall", "codex", "--project", project, "--json"], project, environment)
        save("uninstall.json", uninstall)
        assert uninstall["exit_code"] == 0
        remaining = tomllib.loads(registration.read_text())
        assert "decision_browser" not in remaining.get("mcp_servers", {})
        assert remaining["project_doc_max_bytes"] == 65536
        assert not list(runtime.rglob("decision-browser-rust-cdp-*"))
        remove_owned_scratch(scratch, ownership)
        save("cleanup.json", {"own_registration_removed": True, "unrelated_option_preserved": True,
                              "own_runtime_profiles_remaining": [], "own_scratch": str(scratch),
                              "owned_private_root_removed": True,
                              "scratch_owner_sha256": ownership["marker_sha256"],
                              "user_registrations_read_or_written": False})
    assert outcome is not None
    print(json.dumps({"driver_exit_code": outcome["exit_code"], "stdout": outcome["stdout"]}))
    assert outcome["exit_code"] in (0, 1), "unexpected driver process failure"


if __name__ == "__main__":
    main()
