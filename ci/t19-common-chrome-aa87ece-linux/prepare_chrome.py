"""Fetch and inspect one official Chrome for Testing Linux archive."""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import stat
import subprocess
import urllib.request
import zipfile

VERSION = "160.0.8195.19"
URL = f"https://storage.googleapis.com/chrome-for-testing-public/{VERSION}/linux64/chrome-linux64.zip"
MAX_ARCHIVE = 384 * 1024 * 1024
MAX_MEMBER = 512 * 1024 * 1024
MAX_EXPANDED = 1536 * 1024 * 1024
ROOT = "chrome-linux64"
EXPECTED_BYTES = 216166618
EXPECTED_GENERATION = "1796770098266579"
EXPECTED_ETAG = '"779d78b1ec305fa1390a046e2b98afaa"'
EXPECTED_MD5 = "d514sewwX6E5CgRuK5ivqg=="
EXPECTED_CRC32C = "3eDeMQ=="


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *_args, **_kwargs):
        return None


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def download(destination, opener=None):
    opener = opener or urllib.request.build_opener(NoRedirect())
    request = urllib.request.Request(URL, headers={"Accept-Encoding": "identity", "User-Agent": "decision-browser-owned-chrome-readiness"})
    with opener.open(request, timeout=90) as response:
        assert response.status == 200 and response.geturl() == URL
        headers = response.headers
        length = int(headers["Content-Length"])
        assert length == EXPECTED_BYTES and 0 < length <= MAX_ARCHIVE
        assert headers.get("Content-Type", "").split(";", 1)[0].lower() == "application/zip"
        assert headers.get("x-goog-generation") == EXPECTED_GENERATION
        assert headers.get("ETag") == EXPECTED_ETAG
        assert headers.get("Content-Encoding", "identity") == "identity"
        if headers.get("x-goog-stored-content-length"):
            assert int(headers["x-goog-stored-content-length"]) == length
        retained = {}
        for name in ("Content-Type", "Content-Length", "Content-Encoding", "ETag", "Last-Modified",
                     "x-goog-generation", "x-goog-metageneration", "x-goog-hash",
                     "x-goog-stored-content-length", "x-goog-stored-content-encoding"):
            value = ", ".join(headers.get_all(name, []))
            if value:
                assert len(value) <= 1024 and not any(ord(char) < 32 or ord(char) == 127 for char in value)
                retained[name.lower()] = value
        total = 0
        checksum = hashlib.md5(usedforsecurity=False)
        with destination.open("xb") as output:
            while True:
                chunk = response.read(1024 * 1024)
                if not chunk:
                    break
                total += len(chunk)
                assert total <= length
                checksum.update(chunk)
                output.write(chunk)
        assert total == length
        google_hashes = ",".join(headers.get_all("x-goog-hash", [])).split(",")
        md5_values = [value.strip()[4:] for value in google_hashes if value.strip().startswith("md5=")]
        crc_values = [value.strip()[7:] for value in google_hashes if value.strip().startswith("crc32c=")]
        assert md5_values == [EXPECTED_MD5] and crc_values == [EXPECTED_CRC32C]
        assert base64.b64decode(md5_values[0], validate=True) == checksum.digest()
    return {"url": URL, "redirects": 0, "bytes": total, "sha256": sha(destination),
            "headers": retained, "google_md5_matches": True, "tls": "default_https_validation"}


def member_path(name):
    path = PurePosixPath(name.rstrip("/"))
    assert name and not name.startswith("/") and "\\" not in name
    assert not any(ord(char) < 32 or ord(char) == 127 for char in name)
    assert all(part not in ("", ".", "..") for part in name.rstrip("/").split("/"))
    assert path.parts[0] == ROOT
    return path


def extract(archive, destination):
    assert archive.is_file() and not archive.is_symlink() and 0 < archive.stat().st_size <= MAX_ARCHIVE
    assert not destination.exists()
    inventory = {}
    with zipfile.ZipFile(archive) as source:
        members = source.infolist()
        assert 0 < len(members) <= 4096
        assert len({item.filename.rstrip("/") for item in members}) == len(members)
        assert sum(item.file_size for item in members) <= MAX_EXPANDED
        for item in members:
            member_path(item.filename)
            mode = item.external_attr >> 16
            assert stat.S_IFMT(mode) in (0, stat.S_IFDIR if item.is_dir() else stat.S_IFREG)
            assert not mode & 0o7000 and not item.flag_bits & 1
            assert 0 <= item.file_size <= MAX_MEMBER
        binary_info = source.getinfo(ROOT + "/chrome")
        assert not binary_info.is_dir() and binary_info.external_attr >> 16 & 0o111
        destination.mkdir(mode=0o700)
        for item in members:
            relative = member_path(item.filename)
            target = destination.joinpath(*relative.parts)
            if item.is_dir():
                target.mkdir(mode=0o700, parents=True, exist_ok=True)
                continue
            target.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
            digest = hashlib.sha256()
            size = 0
            with source.open(item) as src, target.open("xb") as output:
                while True:
                    chunk = src.read(1024 * 1024)
                    if not chunk:
                        break
                    size += len(chunk)
                    assert size <= item.file_size
                    digest.update(chunk)
                    output.write(chunk)
            assert size == item.file_size
            target.chmod(0o700 if item.external_attr >> 16 & 0o111 else 0o600)
            inventory[str(relative)] = {"bytes": size, "sha256": digest.hexdigest(),
                                        "executable": bool(item.external_attr >> 16 & 0o111)}
    binary = destination / ROOT / "chrome"
    with binary.open("rb") as source:
        header = source.read(64)
    assert len(header) == 64 and header[:6] == b"\x7fELF\x02\x01" and header[18:20] == b"\x3e\x00"
    return {"binary": str(binary.resolve()), "binary_sha256": sha(binary), "format": "ELF64_LSB_x86_64",
            "elf_header_hex": header.hex(), "archive_members": len(members),
            "expanded_bytes": sum(item.file_size for item in members),
            "compressed_member_bytes": sum(item.compress_size for item in members),
            "file_count": len(inventory), "files": inventory}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--scratch", type=Path, required=True)
    args = parser.parse_args()
    assert os.getuid() != 0
    evidence = args.evidence.resolve(strict=True)
    scratch = args.scratch.resolve(strict=True)
    inputs = scratch / "inputs"
    inputs.mkdir(mode=0o700)
    archive = inputs / "chrome-linux64.zip"
    downloaded = download(archive)
    (evidence / "download.json").write_text(json.dumps(downloaded, indent=2) + "\n")
    prepared = extract(archive, scratch / "extracted")
    (evidence / "extraction.json").write_text(json.dumps(prepared, indent=2) + "\n")
    environment = {name: os.environ[name] for name in ("PATH", "LANG", "LC_ALL", "TMPDIR") if name in os.environ}
    version = subprocess.check_output([prepared["binary"], "--version"], env=environment, text=True, timeout=30).strip()
    assert version == "Google Chrome for Testing " + VERSION, version
    receipt = {"status": "VERIFIED_OFFICIAL_LINUX_CHROME", "version": VERSION,
               "actual_version": version, "download": downloaded, "extracted": prepared,
               "system_changes": False, "sandbox_disabled": False,
               "original_archive_retained_in_evidence": False,
               "archive_and_binary_storage": "owned_temporary_runtime_only"}
    with (evidence / "chrome-input.json").open("x") as output:
        json.dump(receipt, output, indent=2)
        output.write("\n")
    print(prepared["binary"])


if __name__ == "__main__":
    main()
