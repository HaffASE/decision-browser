"""Exact prior native binary provenance and frozen original-seven source binding."""
import hashlib
import json
from pathlib import Path

SOURCE = "818cff58f1db11a4ad80440168cd6987c4cea61c"
TREE = "a83a674f10d9f9527a5e733b73ace7a9232b3787"
CODEX_ARCHIVE_BYTES = 117338284
CODEX_ARCHIVE_SHA = "9ed2110b4f0a2792faa7ee5a6bec2c56c14204470affbdef0f03c4c184299c42"
CODEX_SHA = "fa832e9d70ff4dd36ae29ac1fa3bfa58f37d4a54e5c0ebfa7b05829bdadf28b0"
HERE = Path(__file__).resolve().parent


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def elf_header(path):
    with path.open("rb") as handle:
        header = handle.read(64)
    assert len(header) == 64 and header[:6] == b"\x7fELF\x02\x01"
    assert header[18:20] == b"\x3e\x00"
    return header.hex()


def verify_payload(payload=HERE):
    pins = json.loads((payload / "input-provenance.json").read_bytes())
    assert pins["source_commit"] == SOURCE and pins["source_tree"] == TREE
    for name, digest in pins["mac_harness_files"].items():
        assert sha(payload / name) == digest
    frozen = json.loads((payload / "frozen-sources.json").read_bytes())
    assert frozen["source_commit"] == SOURCE and frozen["source_tree"] == TREE
    for entry in frozen["files"]:
        assert sha(payload / "frozen" / entry["path"]) == entry["sha256"]
        assert pins["fixture_sources"]["frozen/" + entry["path"]] == entry["sha256"]
    assert sha(payload / "fixture-host.rs") == pins["fixture_sources"]["src/main.rs"]
    return pins


def verify_provenance(archive, fixture):
    pins = verify_payload()
    assert sha(fixture) == pins["fixture_sha256"]
    header = elf_header(fixture)
    for name, digest in pins["official_members"].items():
        assert hashlib.sha256(archive.read(name)).hexdigest() == digest
    runtime = json.loads(archive.read("runtime-inputs.json"))
    assert runtime["source_commit"] == SOURCE and runtime["source_tree"] == TREE
    assert runtime["fixture_build_sources_sha256"] == pins["fixture_sources"]
    for name, digest in pins["fixture_sources"].items():
        assert hashlib.sha256(archive.read("fixture/" + name)).hexdigest() == digest
    for name in ("fixture_binary_sha256", "product_archive_sha256", "product_binary_sha256", "codex_binary_sha256"):
        expected = pins["fixture_sha256"] if name == "fixture_binary_sha256" else pins[name]
        assert runtime[name] == expected
    previous = json.loads(archive.read("verified-native.json"))
    assert previous["status"] == "PASS_NATIVE_LINUX_HUMAN_READINESS_ONLY"
    assert previous["fixture_binary_sha256"] == pins["fixture_sha256"]
    assert previous["source_commit"] == SOURCE and previous["source_tree"] == TREE
    assert previous["human_T16"] == "PENDING" and previous["mcp_task_starts"] == 0
    return {"status": "PINNED_NATIVE_HELPER_AND_FROZEN_SOURCES_VERIFIED",
            "fixture_sha256": pins["fixture_sha256"], "elf_header_hex": header,
            "fixture_sources_sha256": pins["fixture_sources"],
            "previous_proof_members_sha256": pins["official_members"],
            "previous_proof_kind": "READINESS_ONLY_NO_TASK_ACCEPTANCE"}


if __name__ == "__main__":
    print(json.dumps({"status": "VERIFIED_FROZEN_ORIGINAL_SEVEN_PAYLOAD", "pins": verify_payload()}, sort_keys=True))
