"""Install hash-pinned public PyPI wheels into one owned CI virtualenv."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import zipfile

from jev_support import WHEEL_SHA, REQUIREMENTS_SHA, requirements


def run(command, env, cwd, log):
    with log.open("xb") as output:
        process = subprocess.run(command, env=env, cwd=cwd, stdout=output, stderr=subprocess.STDOUT,
                                 stdin=subprocess.DEVNULL, timeout=240)
    assert process.returncode == 0, "dependency_command_failed:" + log.name


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--payload", type=Path, required=True)
    parser.add_argument("--runtime", type=Path, required=True)
    parser.add_argument("--evidence", type=Path, required=True)
    args = parser.parse_args()
    runtime = args.runtime.resolve(strict=True)
    evidence = args.evidence.resolve(strict=True)
    payload = args.payload.resolve(strict=True)
    assert runtime.parent == Path("/tmp").resolve() and runtime.name.startswith("jm.")
    assert sys.version_info[:3] == (3, 13, 5)
    # Isolated pip plus an empty home and absence of system/site config prevents extra indexes.
    for path in (Path("/etc/pip.conf"), Path("/etc/xdg/pip/pip.conf"),
                 Path("/Library/Application Support/pip/pip.conf")):
        assert not path.exists(), "unexpected_system_pip_configuration"
    home, config, temp = runtime / "h", runtime / "x", runtime / "t"
    for directory in (home, config, temp):
        directory.mkdir(mode=0o700)
    environment = {key: os.environ[key] for key in ("PATH", "LANG", "LC_ALL") if key in os.environ}
    environment.update(HOME=str(home), XDG_CONFIG_HOME=str(config), TMPDIR=str(temp),
                       PIP_CONFIG_FILE="/dev/null", PIP_NO_INPUT="1")
    venv = runtime / "v"
    run([sys.executable, "-m", "venv", str(venv)], environment, runtime, evidence / "venv-create.log")
    assert not (venv / "pip.conf").exists()
    python = str(venv / "bin/python")
    wheelhouse = runtime / "w"
    wheelhouse.mkdir(mode=0o700)
    req = payload / "jev_requirements.txt"
    assert hashlib.sha256(req.read_bytes()).hexdigest() == REQUIREMENTS_SHA
    expected = requirements(req.read_bytes())
    common = [python, "-m", "pip", "--isolated", "--disable-pip-version-check"]
    download = [*common, "download", "--index-url", "https://pypi.org/simple", "--require-hashes",
                "--only-binary=:all:", "--no-cache-dir", "--dest", str(wheelhouse), "-r", str(req)]
    run(download, environment, runtime, evidence / "dependency-download.log")
    inventory = {}
    for path in sorted(wheelhouse.iterdir()):
        assert path.is_file() and not path.is_symlink() and path.suffix == ".whl"
        name, version, *_ = path.name.split("-")
        name = name.replace("_", "-").lower()
        assert name not in inventory and name in expected
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        assert version == expected[name]["version"] and digest in expected[name]["sha256"]
        inventory[name] = {"file": path.name, "version": version, "sha256": digest,
                           "bytes": path.stat().st_size}
    assert set(inventory) == set(expected)
    assert inventory["jev-ra"]["sha256"] == WHEEL_SHA
    run([*common, "install", "--no-index", "--find-links", str(wheelhouse), "--require-hashes",
         "--only-binary=:all:", "--no-cache-dir", "--report", str(evidence / "dependency-install-report.json"),
         "-r", str(req)], environment, runtime, evidence / "dependency-install.log")
    run([*common, "check"], environment, runtime, evidence / "dependency-check.log")
    # Compare installed package sources with the exact downloaded wheels, without importing clients.
    site = Path(subprocess.check_output([python, "-c", "import sysconfig; print(sysconfig.get_paths()['purelib'])"],
                                       env=environment, cwd=runtime, text=True).strip())
    assert site.resolve(strict=True).is_relative_to(venv.resolve(strict=True))
    installed = {}
    for name in ("jev-ra", "browser-harness"):
        row = inventory[name]
        sources = {}
        with zipfile.ZipFile(wheelhouse / row["file"]) as archive:
            for member in archive.namelist():
                if member.endswith(".py"):
                    target = site / member
                    assert target.resolve(strict=True).is_relative_to(site.resolve(strict=True))
                    assert target.read_bytes() == archive.read(member), member
                    sources[member] = hashlib.sha256(target.read_bytes()).hexdigest()
        assert sources
        installed[name] = {"version": row["version"], "wheel_sha256": row["sha256"],
                           "verified_python_files": len(sources), "sources_sha256": sources}
    receipt = {"status": "VERIFIED_PUBLIC_PYPI_WHEELS_AND_INSTALLED_SOURCES",
               "python": sys.version, "python_executable": python,
               "jev_ra_wheel_sha256": inventory["jev-ra"]["sha256"], "wheel_inventory": inventory,
               "installed": installed, "download_command": download,
               "public_index": "https://pypi.org/simple", "hashes_required": True,
               "binary_wheels_only": True, "install_from_downloaded_wheels_only": True,
               "environment_keys": sorted(environment), "personal_configuration_read": False}
    with (evidence / "dependency-verification.json").open("x") as output:
        json.dump(receipt, output, indent=2)
        output.write("\n")
    print(python)


if __name__ == "__main__":
    main()
