"""Fetch exact T17 product and exact-readiness fixture inputs from retained artifacts."""

import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import stat
import tempfile
import urllib.error
import urllib.parse
import urllib.request
import zipfile

SOURCE = "818cff58f1db11a4ad80440168cd6987c4cea61c"
TREE = "a83a674f10d9f9527a5e733b73ace7a9232b3787"
RUN_ID = 48656446694
ARTIFACT_ID = 16460998340
MAX_ZIP = 64 * 1024 * 1024
INPUTS = {
    "t17": {
        "artifact_id": ARTIFACT_ID, "run_id": RUN_ID,
        "zip_sha256": "2e313482804ca245187a76f69cb9565fccb05438893ece772c6be9f664dd1a8e",
    },
    "readiness": {
        "artifact_id": 16466280483, "run_id": 48667466987,
        "zip_sha256": "2218b689c6cf81ca4a51ab82690ca065316f881e2196cafb240d82a56b236c9f",
    },
}
SPECS = {
    "decision-browser-0.4.0-x86_64-unknown-linux-gnu.tar.gz": (
        "t17", "inputs/decision-browser-0.4.0-x86_64-unknown-linux-gnu.tar.gz", 2948384,
        "051a18ade918fbbce182467207193784c3c5b12e55c60d54e0013c897c8d5dad",
    ),
    "fixture-helper": (
        "readiness", "harness/fixture-helper", 28950680,
        "c254aeb696595f5d7f85370c09caa469d4e04f8df94f70f4ef35fd504476584a",
    ),
}


def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def save(path, value):
    with path.open("x") as handle:
        json.dump(value, handle, indent=2)
        handle.write("\n")
    path.chmod(0o600)


def validate_redirect(location):
    parsed = urllib.parse.urlsplit(location)
    assert parsed.scheme == "https" and parsed.username is None and parsed.password is None
    assert parsed.port in (None, 443)
    assert re.fullmatch(r"productionresults[a-z0-9]*\.blob\.core\.windows\.net", parsed.hostname or "")
    assert parsed.path and not parsed.fragment
    return location


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *_args, **_kwargs):
        return None


def download(token, path, kind, opener=None):
    assert isinstance(token, str) and token and "\r" not in token and "\n" not in token
    item = INPUTS[kind]
    api = "https://api.github.com/repos/HaffASE/decision-browser/actions/artifacts/" + str(item["artifact_id"]) + "/zip"
    opener = opener or urllib.request.build_opener(NoRedirect())
    request = urllib.request.Request(api, headers={
        "Authorization": "Bearer " + token, "Accept": "application/vnd.github+json",
        "X-GitHub-Api-Version": "2022-11-28", "User-Agent": "decision-browser-owned-keyless-qa",
    })
    try:
        response = opener.open(request, timeout=30)
    except urllib.error.HTTPError as error:
        assert error.code in (302, 307)
        location = validate_redirect(error.headers.get("Location", ""))
        error.close()
        response = opener.open(urllib.request.Request(location, headers={
            "User-Agent": "decision-browser-owned-keyless-qa",
        }), timeout=60)
    count = 0
    hasher = hashlib.sha256()
    with response, path.open("xb") as handle:
        path.chmod(0o600)
        while True:
            chunk = response.read(1024 * 1024)
            if not chunk:
                break
            count += len(chunk)
            assert count <= MAX_ZIP
            hasher.update(chunk)
            handle.write(chunk)
    assert count > 0 and hasher.hexdigest() == item["zip_sha256"]
    return count


def validate_zip(path, kind):
    assert path.is_file() and not path.is_symlink() and 0 < path.stat().st_size <= MAX_ZIP
    assert sha(path) == INPUTS[kind]["zip_sha256"]
    with zipfile.ZipFile(path) as archive:
        members = archive.infolist()
        assert 0 < len(members) <= 512 and len({item.filename for item in members}) == len(members)
        assert sum(item.file_size for item in members) <= 128 * 1024 * 1024
        for item in members:
            relative = PurePosixPath(item.filename)
            assert relative.parts and not relative.is_absolute() and ".." not in relative.parts
            assert "\\" not in item.filename and "\x00" not in item.filename
            assert stat.S_IFMT(item.external_attr >> 16) in (0, stat.S_IFREG, stat.S_IFDIR)
            assert item.file_size <= 40 * 1024 * 1024


def extract_inputs(archives, output):
    for kind in INPUTS:
        validate_zip(archives[kind], kind)
    output.mkdir(mode=0o700)
    inventory = {}
    for name, (kind, member_name, size, expected) in SPECS.items():
        with zipfile.ZipFile(archives[kind]) as archive:
            member = archive.getinfo(member_name)
            assert not member.is_dir() and member.file_size == size
            with archive.open(member) as handle:
                content = handle.read(size + 1)
        assert len(content) == size and hashlib.sha256(content).hexdigest() == expected
        target = output / name
        with target.open("xb") as handle:
            handle.write(content)
        target.chmod(0o700 if name == "fixture-helper" else 0o600)
        inventory[name] = {"bytes": size, "sha256": expected, "input_artifact": kind}
    from validate_inputs import verify_provenance
    with zipfile.ZipFile(archives["readiness"]) as archive:
        provenance = verify_provenance(archive, output / "fixture-helper")
    receipt = {
        "source_commit": SOURCE, "source_tree": TREE, "format": 1, "status": "VERIFIED_EXACT_T17_AND_HELPER_INPUTS",
        "github_run_id": RUN_ID, "artifact_id": ARTIFACT_ID,
        "official_zip_sha256": INPUTS["t17"]["zip_sha256"],
        "official_zip_bytes": archives["t17"].stat().st_size,
        "selected_inputs": inventory, "provenance": provenance,
        "helper_provenance": {**INPUTS["readiness"], "role": "READINESS_ONLY_FIXTURE_HELPER_AND_SOURCES"},
        "raw_zip_retained": False, "authorization_or_redirect_data_saved": False,
    }
    save(output / "t17-inputs.json", receipt)
    return receipt


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    assert os.environ.get("GITHUB_REPOSITORY") == "HaffASE/decision-browser"
    assert os.environ.get("GITHUB_ACTIONS") == "true"
    assert os.environ.get("GITHUB_REF") == "refs/heads/codex/t16-task-scope-818cff5-linux-keyless-20261211"
    from seal_evidence import initialize
    evidence = initialize(Path(os.environ["GITHUB_WORKSPACE"]))
    output = args.output.resolve()
    assert not output.exists() and output == Path(os.environ["RUNNER_TEMP"]).resolve() / "t16-task-scope-818cff5-input"
    token = os.environ.get("GH_TOKEN")
    assert token
    with tempfile.TemporaryDirectory(prefix="owned-t17-download-", dir=output.parent) as scratch:
        archives = {kind: Path(scratch) / (kind + ".zip") for kind in INPUTS}
        for kind, archive in archives.items():
            download(token, archive, kind)
        extract_inputs(archives, output)
    (evidence / "t17-inputs.json").write_bytes((output / "t17-inputs.json").read_bytes())
    print("verified exact T17 package and readiness fixture inputs")


if __name__ == "__main__":
    try:
        main()
    except Exception:
        raise SystemExit("official_t17_input_preparation_failed")
