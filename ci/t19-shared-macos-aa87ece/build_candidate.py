#!/usr/bin/env python3
"""Build and inspect an exact hosted macOS arm64 candidate for bounded T19 readiness."""

import argparse
import hashlib
import io
import json
import os
from pathlib import Path, PurePosixPath
import platform
import re
import signal
import stat
import struct
import subprocess
import sys
import tarfile
import tempfile

SOURCE = "aa87ece2878ded0b08362456d49e79d7a4ffd799"
TREE = "7b18e392343d29fada3923189b6623b280e08cb1"
LOCK_SHA256 = "833f769103c0bc5ec9bd2c60d86094b3ef7d7dcaa7afcc927ce075d06a181898"
TARGET = "aarch64-apple-darwin"
BUNDLE = "decision-browser-0.4.0-" + TARGET
ARCHIVE = BUNDLE + ".tar.gz"
SCOPE = "Hosted macOS arm64 build and bounded archive installation smoke for exact source. Full native T17 and scored T19 are pending their own checks."


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def safe_name(name):
    path = PurePosixPath(name.rstrip("/"))
    require(name and not path.is_absolute() and "\\" not in name, "unsafe archive name")
    require(all(part not in ("", ".", "..") for part in name.rstrip("/").split("/")), "unsafe archive path component")
    require(all(ord(character) >= 32 and ord(character) != 127 for character in name), "archive path contains control characters")
    return path


def regular_members(archive, count_limit, byte_limit):
    members, names, total = [], set(), 0
    for member in archive:
        safe_name(member.name)
        name = member.name.rstrip("/")
        total += member.size
        require(name not in names and len(members) < count_limit, "duplicate or excessive archive members")
        require(member.isdir() or member.isfile(), "archive link or special member")
        require(not member.mode & 0o7000 and member.size <= byte_limit and total <= byte_limit, "archive permissions or byte limit")
        require(not any(part.startswith("._") for part in PurePosixPath(name).parts), "AppleDouble member")
        names.add(name)
        members.append(member)
    return members


def macho_arm64(data):
    require(len(data) >= 32 and data[:4] == b"\xcf\xfa\xed\xfe", "native thin Mach-O 64 required")
    require(struct.unpack_from("<I", data, 4)[0] == 0x0100000C, "Mach-O arm64 CPU required")
    require(struct.unpack_from("<I", data, 12)[0] == 2, "Mach-O executable required")


def audit_bundle(data, forbidden):
    require(len(data) <= 64 * 1024 * 1024, "candidate archive exceeds byte limit")
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as archive:
        members = regular_members(archive, 8, 64 * 1024 * 1024)
        expected = {BUNDLE, BUNDLE + "/bin"} | {BUNDLE + "/" + name for name in (
            "bin/decision-browser", "LICENSE", "THIRD_PARTY_NOTICES.md", "README.md", "manifest.json", "SHA256SUMS")}
        require({member.name.rstrip("/") for member in members} == expected, "candidate archive inventory differs")
        files = {}
        for member in members:
            metadata = json.dumps(member.pax_headers, ensure_ascii=False).encode(errors="surrogatepass")
            require(not any(prefix in metadata for prefix in forbidden), "candidate metadata retains a private host path")
            if member.isfile():
                contents = archive.extractfile(member).read()
                require(not any(prefix in contents for prefix in forbidden), "candidate retains a private host path")
                files[member.name[len(BUNDLE) + 1:]] = contents
        binary = files["bin/decision-browser"]
        macho_arm64(binary)
        require(archive.getmember(BUNDLE + "/bin/decision-browser").mode & 0o111, "native executable mode missing")
        manifest = json.loads(files["manifest.json"])
        require(manifest == {"format": 1, "version": "0.4.0", "target": TARGET, "platform": "darwin",
                             "arch": "arm64", "file": "decision-browser", "sha256": digest(binary)}, "native bundle manifest differs")
        require(files["SHA256SUMS"].decode() == digest(binary) + "  bin/decision-browser\n", "native inner checksum differs")
    return manifest, binary


def unpack_source(data, destination):
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:") as archive:
        members = regular_members(archive, 2048, 64 * 1024 * 1024)
        for member in members:
            target = destination.joinpath(*PurePosixPath(member.name).parts)
            if member.isdir():
                target.mkdir(parents=True, exist_ok=True)
            else:
                target.parent.mkdir(parents=True, exist_ok=True)
                with target.open("xb") as stream:
                    stream.write(archive.extractfile(member).read())
                target.chmod(0o755 if member.mode & 0o111 else 0o644)


def snapshot(root):
    files = {}
    for path in sorted(root.rglob("*")):
        require(not path.is_symlink(), "source snapshot contains a symlink")
        if path.is_file():
            files[str(path.relative_to(root))] = {"sha256": digest(path.read_bytes()), "executable": bool(path.stat().st_mode & 0o111)}
    return files


def build(repo, candidate, evidence):
    require(all(path.is_absolute() for path in (repo, candidate, evidence)), "all paths must be absolute")
    repo = repo.resolve(strict=True)
    candidate = candidate.parent.resolve(strict=True) / candidate.name
    evidence = evidence.parent.resolve(strict=True) / evidence.name
    require(not candidate.exists() and not evidence.exists() and not candidate.is_symlink() and not evidence.is_symlink(), "candidate and evidence must be new")
    require(not candidate.is_relative_to(repo), "candidate must be outside the checkout")
    require(not evidence.is_relative_to(repo) or evidence == repo / "t19-shared-macos-evidence/build", "evidence must use the designated checkout directory or remain outside")
    require(candidate != evidence and not candidate.is_relative_to(evidence) and not evidence.is_relative_to(candidate), "candidate and evidence directories must be separate")
    evidence.mkdir(mode=0o700)
    receipt = {"format": 1, "status": "INCOMPLETE", "scope": SCOPE, "source_commit": SOURCE, "source_tree": TREE,
               "archive_filename": ARCHIVE, "smoke_pass": False, "score": None, "full_T17": False,
               "external_provider_calls": 0, "paid_provider_calls": 0, "commands": []}
    private_prefixes = []

    def redact(value):
        for original, replacement in sorted(private_prefixes, key=lambda pair: len(pair[0]), reverse=True):
            value = value.replace(original, replacement)
        return re.sub(r"/(?:Users|home)/[^/\s\"']+", "/build/user", value)

    with tempfile.TemporaryDirectory(prefix="t19-hosted-build-", dir=candidate.parent) as temporary:
        work = Path(temporary)
        home = Path(os.environ["HOME"]).resolve(strict=True)
        private_prefixes.extend([(str(repo), "/build/checkout"), (str(work), "/build/work"),
                                 (str(home), "/build/home"), (str(candidate), "/build/candidate"),
                                 (str(evidence), "/build/evidence")])
        for value in (os.environ.get("TMPDIR"), os.environ.get("RUNNER_TEMP"), os.environ.get("CARGO_HOME"), os.environ.get("RUSTUP_HOME")):
            if value:
                private_prefixes.append((str(Path(value).resolve()), "/build/cache"))
        source, target, cargo_home, config, temp = [work / leaf for leaf in ("source", "target", "cargo", "config", "tmp")]
        for path in (source, cargo_home, config, temp):
            path.mkdir(mode=0o700)
        environment = {key: os.environ[key] for key in ("PATH", "HOME", "LANG", "LC_ALL", "DEVELOPER_DIR", "RUSTUP_HOME") if key in os.environ}
        environment.update(RUSTUP_TOOLCHAIN="1.100.0", CARGO_TARGET_DIR=str(target), CARGO_HOME=str(cargo_home),
                           CARGO_BUILD_JOBS="2", CARGO_INCREMENTAL="0", CARGO_NET_RETRY="2", XDG_CONFIG_HOME=str(config),
                           XDG_CACHE_HOME=str(work / "cache"), TMPDIR=str(temp), COPYFILE_DISABLE="1", COPY_EXTENDED_ATTRIBUTES_DISABLE="1",
                           DECISION_BROWSER_PROVIDER="local", DECISION_BROWSER_CONFIG_FILE=str(config / "absent-provider.json"))
        remaps = {str(home): "/build/home", str(repo): "/build/checkout", str(work): "/build/work"}
        if os.environ.get("TMPDIR"):
            remaps[str(Path(os.environ["TMPDIR"]).resolve())] = "/build/tmp"
        environment["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join("--remap-path-prefix=" + name + "=" + mapped for name, mapped in remaps.items())

        def capture(command, cwd=repo):
            return subprocess.check_output(command, cwd=cwd, env=environment, text=True, stderr=subprocess.STDOUT).strip()

        def run(label, command, cwd=source):
            raw = work / (label + ".raw.log")
            log = evidence / (label + ".log")
            code = None
            try:
                with raw.open("xb") as stream:
                    process = subprocess.Popen(command, cwd=cwd, env=environment, stdin=subprocess.DEVNULL,
                                               stdout=stream, stderr=subprocess.STDOUT, start_new_session=True)
                    try:
                        code = process.wait(timeout=1800)
                    except subprocess.TimeoutExpired:
                        os.killpg(process.pid, signal.SIGTERM)
                        try:
                            process.wait(timeout=10)
                        except subprocess.TimeoutExpired:
                            os.killpg(process.pid, signal.SIGKILL)
                            process.wait()
                        code = 124
            finally:
                log.write_text(redact(raw.read_text(errors="replace")))
                receipt["commands"].append({"name": label, "argv": [redact(str(part)) for part in command],
                                            "log": log.name, "log_sha256": digest(log.read_bytes()), "exit_code": code})
            require(code == 0, label + " failed")

        try:
            require(platform.system() == "Darwin" and platform.machine() == "arm64", "native macOS arm64 required")
            require(sys.version_info[:3] == (3, 13, 5), "Python 3.13.5 required")
            require(os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted" and os.environ.get("RUNNER_OS") == "macOS"
                    and os.environ.get("RUNNER_ARCH") == "ARM64", "GitHub hosted macOS ARM64 attestation required")
            receipt["host"] = {"system": platform.system(), "machine": platform.machine(), "python": platform.python_version(),
                               "macos": capture(["sw_vers", "-productVersion"]), "runner_os": "macOS", "runner_arch": "ARM64",
                               "runner_environment": "github-hosted", "image_os": os.environ.get("ImageOS"), "image_version": os.environ.get("ImageVersion")}
            require(receipt["host"]["macos"].split(".")[0] == "15", "macOS 15 runner required")
            require(capture(["sysctl", "-n", "hw.optional.arm64"]) == "1", "arm64 hardware required")
            head = capture(["git", "rev-parse", "HEAD"])
            parents = capture(["git", "show", "-s", "--format=%P", "HEAD"]).split()
            require(head == SOURCE or parents == [SOURCE], "checkout must be source or its sole-parent transport")
            require(capture(["git", "rev-parse", SOURCE + "^{tree}"]) == TREE, "source tree differs")
            require(not capture(["git", "status", "--porcelain", "--untracked-files=no"]), "tracked checkout changed")
            receipt.update(checkout_commit=head, checkout_parents=parents, cargo_lock_sha256=LOCK_SHA256)
            data = subprocess.check_output(["git", "archive", "--format=tar", SOURCE], cwd=repo, env=environment)
            unpack_source(data, source)
            before = snapshot(source)
            require(len(before) == 624 and digest((source / "Cargo.lock").read_bytes()) == LOCK_SHA256, "source inventory or locked dependencies differ")
            receipt["source_archive_sha256"] = digest(data)
            receipt["source_inventory_sha256"] = digest(json.dumps(before, sort_keys=True).encode())
            rust = capture(["rustc", "-vV"])
            require(rust.splitlines()[0].startswith("rustc 1.100.0 ") and "host: " + TARGET in rust, "pinned native Rust toolchain required")
            receipt["rust_version"] = rust
            receipt["cargo_version"] = capture(["cargo", "--version"])
            sdk = capture(["xcrun", "--sdk", "macosx", "--show-sdk-path"])
            environment["SDKROOT"] = sdk
            receipt["sdk_version"] = capture(["xcrun", "--sdk", "macosx", "--show-sdk-version"])
            receipt["sdk"] = redact(sdk)
            receipt["xcode_version"] = capture(["xcodebuild", "-version"])
            run("build", ["cargo", "build", "--locked", "--release", "--bin", "decision-browser"])
            binary = target / "release/decision-browser"
            require(binary.is_file() and not binary.is_symlink() and binary.stat().st_mode & stat.S_IXUSR, "built executable missing")
            macho_arm64(binary.read_bytes())
            require(capture(["lipo", "-archs", str(binary)]) == "arm64", "built executable has other architectures")
            run("package", ["sh", "scripts/build-native-release.sh", "--output", str(candidate), "--binary", str(binary), "--target", TARGET, "--version", "0.4.0"])
            require(sorted(path.name for path in candidate.iterdir()) == ["SHA256SUMS", ARCHIVE], "candidate output inventory differs")
            archive = (candidate / ARCHIVE).read_bytes()
            forbidden = [name.encode() for name, _ in private_prefixes] + [b"/Users/", b"/home/", b"/private/var/folders/"]
            manifest, retained = audit_bundle(archive, forbidden)
            require(retained == binary.read_bytes(), "packaged Mach-O differs from newly built binary")
            require((candidate / "SHA256SUMS").read_text() == digest(archive) + "  " + ARCHIVE + "\n", "outer candidate checksum differs")
            receipt.update(archive_sha256=digest(archive), binary_sha256=digest(retained), bundle_root=BUNDLE,
                           bundle_manifest=manifest, archive_members=8, private_paths_absent=True)
            run("archive-smoke", ["sh", "scripts/smoke-native-package.sh", str(candidate)])
            require(before == snapshot(source), "build or smoke changed exact source")
            require(capture(["git", "rev-parse", "HEAD"]) == head and not capture(["git", "status", "--porcelain", "--untracked-files=no"]), "checkout changed during build")
            receipt.update(status="PASS", smoke_pass=True, source_worktree_clean=True)
        except BaseException as error:
            receipt["error"] = redact(type(error).__name__ + ": " + str(error))
            raise
        finally:
            with (evidence / "build.json").open("x") as stream:
                stream.write(redact(json.dumps(receipt, indent=2)) + "\n")
    return receipt


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("repo", "candidate", "evidence"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    proof = build(args.repo, args.candidate, args.evidence)
    print(json.dumps({"status": proof["status"], "source_commit": SOURCE, "archive_sha256": proof["archive_sha256"],
                      "binary_sha256": proof["binary_sha256"], "smoke_pass": proof["smoke_pass"]}))


if __name__ == "__main__":
    main()
