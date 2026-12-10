"""Fetch and inspect one official Chrome for Testing macOS arm64 archive."""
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
URL = f"https://storage.googleapis.com/chrome-for-testing-public/{VERSION}/mac-arm64/chrome-mac-arm64.zip"
MAX_ARCHIVE = 384 * 1024 * 1024
MAX_MEMBER = 512 * 1024 * 1024
MAX_EXPANDED = 1536 * 1024 * 1024
ROOT = "chrome-mac-arm64"
EXPECTED_BYTES = 201738660
EXPECTED_GENERATION = "1796771703347013"
EXPECTED_ETAG = '"471bd418e12663be0d98ad60ab35cf13"'
EXPECTED_MD5 = "RxvUGOEmY74NmK1gqzXPEw=="
EXPECTED_CRC32C = None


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
        assert md5_values == [EXPECTED_MD5]
        assert not crc_values or len(crc_values) == 1 and len(base64.b64decode(crc_values[0], validate=True)) == 4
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
    links = set()
    with zipfile.ZipFile(archive) as source:
        members = source.infolist()
        assert 0 < len(members) <= 4096
        assert len({item.filename.rstrip("/") for item in members}) == len(members)
        assert sum(item.file_size for item in members) <= MAX_EXPANDED
        for item in members:
            path = member_path(item.filename)
            mode = item.external_attr >> 16
            kind = stat.S_IFMT(mode)
            assert kind in (0, stat.S_IFDIR, stat.S_IFREG, stat.S_IFLNK)
            assert not mode & 0o7000 and not item.flag_bits & 1
            assert 0 <= item.file_size <= MAX_MEMBER
            if kind == stat.S_IFLNK:
                assert 0 < item.file_size < 2048
                target = source.read(item).decode("utf-8")
                relative = PurePosixPath(target)
                assert target and not relative.is_absolute() and "\\" not in target and "\x00" not in target
                location = destination.joinpath(*path.parts).parent / target
                assert location.resolve().is_relative_to(destination.resolve())
                links.add(path)
        for item in members:
            assert not any(parent in links for parent in member_path(item.filename).parents)
        binary_name = ROOT + "/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing"
        binary_info = source.getinfo(binary_name)
        assert stat.S_IFMT(binary_info.external_attr >> 16) in (0, stat.S_IFREG)
        assert binary_info.external_attr >> 16 & 0o111
        destination.mkdir(mode=0o700)
        subprocess.run(["/usr/bin/ditto", "-x", "-k", str(archive), str(destination)], check=True)
        for item in members:
            if item.is_dir():
                continue
            target = destination.joinpath(*member_path(item.filename).parts)
            assert target.resolve(strict=True).is_relative_to(destination.resolve(strict=True))
            if target.is_symlink():
                assert member_path(item.filename) in links
                continue
            assert target.is_file() and target.stat().st_size == item.file_size
            inventory[item.filename] = {"bytes": item.file_size, "sha256": sha(target),
                                        "executable": bool(item.external_attr >> 16 & 0o111)}
    binary = destination / binary_name
    assert not binary.is_symlink()
    with binary.open("rb") as stream:
        header = stream.read(32)
    assert len(header) == 32 and header[:4] == bytes.fromhex("cffaedfe") and header[4:8] == bytes.fromhex("0c000001")
    return {"binary": str(binary.resolve()), "binary_sha256": sha(binary), "format": "MachO64_arm64",
            "mach_o_header_hex": header.hex(), "archive_members": len(members),
            "expanded_bytes": sum(item.file_size for item in members),
            "compressed_member_bytes": sum(item.compress_size for item in members),
            "file_count": len(inventory), "symlink_count": len(links), "files": inventory}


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
    archive = inputs / "chrome-mac-arm64.zip"
    downloaded = download(archive)
    (evidence / "download.json").write_text(json.dumps(downloaded, indent=2) + "\n")
    prepared = extract(archive, scratch / "extracted")
    (evidence / "extraction.json").write_text(json.dumps(prepared, indent=2) + "\n")
    environment = {name: os.environ[name] for name in ("PATH", "LANG", "LC_ALL", "TMPDIR") if name in os.environ}
    version = subprocess.check_output([prepared["binary"], "--version"], env=environment, text=True, timeout=30).strip()
    assert version == "Google Chrome for Testing " + VERSION, version
    receipt = {"status": "VERIFIED_OFFICIAL_MACOS_CHROME", "version": VERSION,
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
