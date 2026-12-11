"""Fail-closed interface to a separately validated passive T18 observer.

The inert preparation contains no active contract, observer or validation proof.
Those exact reviewed inputs must be vendored before a later approved execution.
"""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import platform
import re
import shlex
import subprocess
import sys
import time
import uuid

SOURCE = "818cff58f1db11a4ad80440168cd6987c4cea61c"
OBSERVATION_SHA = "d595bac289de334a0bcc55bc55e834b7fe17a9d2afee68139fa83b1d3991e807"
HASH = re.compile(r"[a-f0-9]{64}\Z")


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def digest(content):
    return hashlib.sha256(content).hexdigest()


def checked(path, expected):
    require(isinstance(expected, str) and HASH.fullmatch(expected), "observer_validation_pending")
    require(path.is_file() and not path.is_symlink() and path.stat().st_size <= 8 * 1024 * 1024,
            "observer_input_unavailable")
    content = path.read_bytes()
    require(digest(content) == expected, "observer_input_changed")
    return content


def save(path, value):
    with path.open("x", encoding="utf-8") as handle:
        os.chmod(path, 0o600)
        json.dump(value, handle, indent=2)
        handle.write("\n")


def load_policy(path, system):
    require(system in ("linux", "macos"), "observer_platform_changed")
    require(path.is_file() and not path.is_symlink(), "observer_validation_pending")
    policy = json.loads(path.read_bytes())
    require(policy["schema_version"] == 1 and policy["source_commit"] == SOURCE
            and policy["observation_script_sha256"] == OBSERVATION_SHA, "observer_contract_changed")
    own = Path(__file__).resolve().parent
    checked(own / "passive.py", policy["observer_sha256"])
    checked(own / "verify_t18_observation.py", policy["verifier_sha256"])
    proof = json.loads(checked(own / ("observer-validation-" + system + ".json"),
                               policy["validation_receipts"][system]))
    require(proof["source_commit"] == SOURCE and proof["platform"] == system
            and proof["observer_sha256"] == policy["observer_sha256"]
            and proof["observation_complete"] is True and proof["exact_destination_observed"] is True,
            "observer_platform_not_validated")
    return policy


def verifier(policy):
    path = Path(__file__).resolve().parent / "verify_t18_observation.py"
    checked(path, policy["verifier_sha256"])
    spec = importlib.util.spec_from_file_location("qualification_t18_observation", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    require(callable(getattr(module, "verify", None)), "observer_validator_interface_changed")
    return module.verify


def product_child_pid(harness_pid, expected_product):
    """Inspect only children of this owned harness, never an existing browser."""
    if platform.system() == "Linux":
        children = Path(f"/proc/{harness_pid}/task/{harness_pid}/children")
        if not children.is_file():
            return None
        matching = []
        for raw in children.read_text().split():
            try:
                if Path(f"/proc/{int(raw)}/exe").resolve(strict=True) == expected_product:
                    matching.append(int(raw))
            except (OSError, ValueError):
                continue
    else:
        try:
            children = subprocess.check_output(["/usr/bin/pgrep", "-P", str(harness_pid)], text=True,
                                               env={"PATH": "/usr/bin:/bin"}).split()
        except subprocess.CalledProcessError as error:
            if error.returncode == 1:
                return None
            raise
        matching = []
        for raw in children:
            try:
                fields = subprocess.check_output(["/bin/ps", "-p", str(int(raw)), "-o", "ppid=,comm="], text=True,
                                                 env={"PATH": "/usr/bin:/bin"}).strip().split(None, 1)
                if len(fields) == 2 and int(fields[0]) == harness_pid and Path(fields[1]).resolve(strict=True) == expected_product:
                    matching.append(int(raw))
            except (OSError, ValueError, subprocess.CalledProcessError):
                continue
    require(len(matching) <= 1, "observer_product_identity_ambiguous")
    return matching[0] if matching else None


class Attempt:
    def __init__(self, policy, manifest, route, index, output):
        self.policy, self.manifest, self.route = policy, manifest, route
        self.output = output
        self.system = manifest["platform"]
        self.harness_pid = self.product_pid = None
        self.tag = f"t18-{self.system}-{route}-{index}-{uuid.uuid4().hex[:12]}"
        self.stem = f"t18-{route}-products-{index}"
        directory = output / "observation"
        directory.mkdir(mode=0o700, exist_ok=True)
        self.receipt = directory / (self.stem + ".json")
        self.binding = directory / (self.stem + ".binding.json")
        self.launcher = directory / (self.stem + ".launcher.sh")
        own = Path(__file__).resolve().parent
        observation = Path(__file__).resolve().parents[3] / "assets/matrix_observation.js"
        # In staged CI this is repo/ci/qualification-818cff5/paid/observer_adapter.py.
        checked(observation, OBSERVATION_SHA)
        arguments = [sys.executable, "-B", str(own / "passive.py"),
                     "--real-chrome", os.environ["DECISION_BROWSER_CHROME"],
                     "--evidence", str(self.receipt), "--public-run-tag", self.tag,
                     "--observation-source", str(observation), "--expected-observation-sha256", OBSERVATION_SHA]
        with self.launcher.open("x", encoding="utf-8") as handle:
            os.chmod(self.launcher, 0o700)
            handle.write("#!/bin/sh\nunset TYPESAFE_API_KEY OPENAI_API_KEY OPENCODE_API_KEY\nexec "
                         + " ".join(shlex.quote(value) for value in arguments) + ' -- "$@"\n')

    def started(self, harness_pid):
        require(type(harness_pid) is int and harness_pid > 0, "observer_harness_pid_invalid")
        self.harness_pid = harness_pid

    def poll(self):
        observed = product_child_pid(self.harness_pid, Path(self.manifest["product"]["path"]))
        if observed is not None:
            require(self.product_pid in (None, observed), "observer_product_identity_changed")
            self.product_pid = observed

    def finish(self, raw, command):
        observation = binding = None
        # Wait only for this attempt's detached receipt after original product cleanup.
        deadline = time.monotonic() + 12
        while self.receipt.is_file() and not self.receipt.is_symlink() and time.monotonic() < deadline:
            data = self.receipt.read_bytes()
            if data:
                try:
                    json.loads(data)
                    observation = data
                    break
                except (ValueError, UnicodeDecodeError):
                    pass
            time.sleep(0.05)
        if self.receipt.is_symlink():
            result = {"observation_complete": False, "integrity_rejected": True,
                      "stop_reason": "observer_evidence_rejected"}
            save(self.output / "observation" / (self.stem + ".verification.json"), result)
            return result
        if self.receipt.is_file():
            # An existing malformed/empty receipt is an integrity input, not absence.
            observation = self.receipt.read_bytes()
        if self.product_pid is not None:
            save(self.binding, {"product_pid": self.product_pid, "harness_pid": self.harness_pid, "tag": self.tag})
            binding = self.binding.read_bytes()
        try:
            result = verifier(self.policy)(raw, command, observation, binding,
                platform=self.system, route=self.route, tag=self.tag)
            require(isinstance(result, dict) and type(result.get("observation_complete")) is bool,
                    "observer_validator_result_changed")
        except ValueError:
            result = {"observation_complete": False, "integrity_rejected": True,
                      "stop_reason": "observer_evidence_rejected"}
        save(self.output / "observation" / (self.stem + ".verification.json"), result)
        return result


def begin(policy, manifest, route, index, output):
    return Attempt(policy, manifest, route, index, output)


def verify_retained(root, stem, command, manifest, policy):
    directory = root / "observation"
    saved = json.loads((directory / (stem + ".verification.json")).read_bytes())
    binding_path = directory / (stem + ".binding.json")
    observation_path = directory / (stem + ".json")
    binding = binding_path.read_bytes() if binding_path.is_file() else None
    observation = observation_path.read_bytes() if observation_path.is_file() else None
    tag = json.loads(binding)["tag"] if binding else command["observer_tag"]
    result = verifier(policy)((root / (stem + ".jsonl")).read_bytes(),
        (root / (stem + ".command.json")).read_bytes(), observation, binding,
        platform=manifest["platform"], route=command["route"], tag=tag)
    require(result == saved, "retained_observer_result_changed")
    return result
