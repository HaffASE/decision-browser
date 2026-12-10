"""Bind one detached Products observation to an original qualification attempt."""

import argparse
import hashlib
import json
from pathlib import Path
import re


SOURCE = "aa87ece2878ded0b08362456d49e79d7a4ffd799"
OBSERVER = "48463206a3225b0c3e0304c4aa01cca84569898cd12257d62abf298f24377a73"
OBSERVATION_SCRIPT = "d595bac289de334a0bcc55bc55e834b7fe17a9d2afee68139fa83b1d3991e807"
CASE = "public_google_products"
START = "https://about.google/"
DESTINATION = START + "products/"
REQUEST = {
    "goal": "Click the Products link in the main navigation on the About Google homepage.",
    "start_url": START,
    "checks": [{"kind": "route", "expected": DESTINATION}],
    "mode": "isolated",
    "limits": {"max_steps": 8, "max_provider_calls": 12, "max_seconds": 75, "max_input_bytes": 131072},
    "privacy": {"send_images": False},
    "values": {},
    "visual": False,
}
PLATFORMS = {
    "linux": {
        "architecture": "x86_64",
        "product": "6bead67b8636ad274cd43b6a3f8deef4e67c6112449b37741bced9cff9727bdf",
        "harness": "c2c32d6abf2f94ee01a6e9c5d98b790156c20c307d41b5355cc7c72efcff0e4c",
        "routes": ("local", "luna"),
    },
    "macos": {
        "architecture": "aarch64",
        "product": "3239be289c50b05b8fe8a8ba444ed480c975b24a571054eea849f52be46d3e69",
        "harness": "8b8582685439a93dfbba5fad9606f3dac7e8bab9605832ca1b844dc95c19472e",
        "routes": ("local", "luna", "gemini"),
    },
}
COUNT_FIELDS = {
    "mouse_move", "mouse_press", "mouse_release", "mouse_press_acked", "mouse_release_acked", "other_input",
}
MAX_BYTES = 4 * 1024 * 1024


def require(condition, code):
    if not condition:
        raise ValueError(code)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def unique_fields(pairs):
    fields = dict(pairs)
    require(len(fields) == len(pairs), "duplicate_json_field")
    return fields


def parse_object(raw):
    require(0 < len(raw) <= MAX_BYTES, "invalid_record_size")
    try:
        value = json.loads(raw, object_pairs_hook=unique_fields)
    except (UnicodeError, json.JSONDecodeError) as error:
        raise ValueError("invalid_json") from error
    require(isinstance(value, dict), "record_must_be_object")
    return value


def first_outcome(raw, command, platform, route):
    pins = PLATFORMS.get(platform)
    require(pins is not None and route in pins["routes"], "wrong_platform_or_route")
    require(0 < len(raw) <= MAX_BYTES and raw.endswith(b"\n"), "original_row_not_finalized")
    lines = raw.splitlines()
    require(len(lines) == 3, "wrong_original_record_count")
    header, row, summary = (parse_object(line) for line in lines)
    for entry, kind in ((header, "manifest"), (summary, "summary")):
        require(entry["type"] == kind and entry["platform"] == platform and entry["provider"] == route
                and entry["architecture"] == pins["architecture"]
                and entry["binary_sha256"] == pins["product"]
                and type(entry["attempts_per_case"]) is int and entry["attempts_per_case"] == 1,
                "original_candidate_identity_changed")
    require(header["harness_sha256"] == pins["harness"] and header["cases"] == [CASE]
            and header["browser_mode"] == "isolated" and header["admission_mode"] == "task_scope",
            "original_harness_binding_changed")
    require(row["type"] == "case" and row["case"] == CASE and row["provider"] == route
            and row["reported_provider"] == {"local": "local", "luna": "openai", "gemini": "gemini"}[route]
            and row["request"] == REQUEST and type(row["confirmed"]) is bool,
            "original_case_changed")
    form_counts = (row["start_task_calls"], row["startup_forms"], row["step_forms"])
    require(all(type(count) is int for count in form_counts) and form_counts == (1, 0, 0)
            and row["synthetic_step_forms_enabled"] is False and row["synthetic_form_exchanges"] == []
            and row["oracle_kind"] == "public_url_check" and row["oracle"] is None
            and row.get("fixture_observation") is None and row["server_exited_cleanly"] is True,
            "original_attempt_not_isolated_first_start")
    result = row["snapshot"]["result"]
    usage = result["usage"]
    run_id = row["run_id"]
    require(isinstance(run_id, str) and re.fullmatch(r"run-[a-zA-Z0-9_-]{1,96}", run_id)
            and result["run_id"] == run_id and row["snapshot"]["pending_proposal"] is None
            and result["terminal"] not in ("running", "queued", "awaiting_human_admission")
            and isinstance(result["terminal"], str) and result["reason"] != "cleanup_unknown"
            and usage["steps"] in (0, 1) and type(usage["steps"]) is int and row["usage_complete"] is True
            and type(usage["calls"]) is int and 0 <= usage["calls"] <= REQUEST["limits"]["max_provider_calls"]
            and summary["calls_complete"] is True and summary["calls"] == usage["calls"],
            "original_outcome_incomplete")
    confirmed = row["confirmed"]
    require(all(type(count) is int for count in (command["exit_code"], summary["cases"], summary["confirmed"]))
            and command["exit_code"] == (0 if confirmed else 1) and summary["cases"] == 1
            and summary["confirmed"] == int(confirmed), "original_outcome_inconsistent")
    if confirmed:
        require(result["terminal"] == "verified" and result["last_url"] == DESTINATION
                and usage["steps"] == 1 and bool(usage["calls"]) and bool(result["artifact_ids"])
                and result["verification"] == {"external_effect": "unknown", "page_checks": "verified"},
                "original_route_check_missing")
    return {"run_id": run_id, "confirmed": confirmed, "terminal": result["terminal"],
            "logical_browser_steps": usage["steps"], "model_calls": usage["calls"]}


def observe(receipt, binding, command, tag):
    provenance = receipt["run_local_provenance"]
    require(type(receipt["schema_version"]) is int and receipt["schema_version"] == 1
            and receipt["observed_script_sha256"] == OBSERVATION_SCRIPT
            and binding["tag"] == provenance["public_run_tag"] == tag,
            "observer_identity_changed")
    pids = (binding["harness_pid"], binding["product_pid"], provenance["observer_pid"], provenance["chrome_child_pid"])
    require(all(type(pid) is int and pid > 1 for pid in pids) and len(set(pids)) == 4
            and type(command["pid"]) is int and command["pid"] == binding["harness_pid"]
            and binding["product_pid"] == provenance["owner_product_pid"]
            and provenance["profile_pid_verified"] is True and provenance["private_ephemeral_profile"] is True
            and provenance["candidate_binary_changed"] is False,
            "observer_process_binding_changed")
    cleanup = receipt["owned_transport_cleanup"]
    require(set(cleanup) == {"chrome_child_exited", "relay_workers_exited"}
            and all(value is True for value in cleanup.values()),
            "observer_cleanup_unconfirmed")
    modifications = (receipt["added_cdp_commands"], receipt["responses_modified_or_dropped"])
    require(receipt["raw_frames_saved"] is False and all(type(count) is int and count == 0 for count in modifications)
            and receipt["external_effect"] == "unknown"
            and receipt["trusted_dom_click_event_count"] is None, "observer_not_passive")
    counts = receipt["counts"]
    require(set(counts) == COUNT_FIELDS and all(type(value) is int and value >= 0 for value in counts.values()),
            "observer_counts_invalid")
    require(counts["mouse_press"] <= 1 and counts["mouse_release"] <= 1 and counts["other_input"] == 0
            and counts["mouse_press_acked"] <= counts["mouse_press"]
            and counts["mouse_release_acked"] <= counts["mouse_release"], "unexpected_observed_input")
    require(isinstance(receipt["parser_or_provenance_gaps"], list)
            and isinstance(receipt["decoder_error_codes"], list), "observer_gap_schema_invalid")
    sessions, handshakes = receipt["owned_session_count"], receipt["handshakes_observed"]
    require(all(type(value) is int and value >= 0 for value in (sessions, handshakes)), "observer_transport_invalid")
    initial, anchor, pressed, released, destination = (
        receipt[field] for field in ("initial_exact_start_seen", "initial_unique_products_anchor_seen",
                                     "products_geometry_matched_press", "products_geometry_matched_release",
                                     "exact_destination_seen")
    )
    require(all(type(value) is bool for value in (initial, anchor, pressed, released, destination)),
            "observer_flags_invalid")
    inputs = (counts["mouse_press"] == counts["mouse_release"] == 1
              and counts["mouse_press_acked"] == counts["mouse_release_acked"] == 1)
    matched = inputs and pressed and released
    reported_complete = initial and anchor and matched and not receipt["parser_or_provenance_gaps"]
    status = "OBSERVED_SINGLE_PRODUCTS_INPUT" if reported_complete else "OBSERVATION_INCOMPLETE"
    require(receipt["status"] == status and receipt["observation_complete"] is reported_complete,
            "observer_verdict_inconsistent")
    continuous = (not receipt["parser_or_provenance_gaps"] and not receipt["decoder_error_codes"]
                  and sessions == 1 and handshakes >= 1)
    complete = continuous and reported_complete
    return {"observation_complete": complete, "initial_page_snapshot_observed": continuous and initial,
            "unique_products_anchor_observed": continuous and initial and anchor,
            "products_geometry_matched": continuous and matched, "exact_destination_observed": continuous and destination,
            "native_input_counts": counts if continuous else None}


def verify(raw_bytes, command_json_bytes, observation_json_bytes, binding_json_bytes, *, platform, route, tag):
    """Check original bytes and detached witness; absence cannot become T18 success."""
    require(isinstance(tag, str) and re.fullmatch(r"[0-9A-Za-z_-]{1,64}", tag), "invalid_expected_run_tag")
    command = parse_object(command_json_bytes)
    original = first_outcome(raw_bytes, command, platform, route)
    result = {"source_commit": SOURCE, "observer_sha256": OBSERVER, "platform": platform, "route": route,
              "tag": tag, "first_outcome": original, "paid_run": route != "local",
              "raw_sha256": sha(raw_bytes), "command_sha256": sha(command_json_bytes),
              "external_effect": "unknown", "observation_complete": False, "native_input_counts": None}
    if observation_json_bytes is None:
        result["witness_state"] = "missing"
        return result
    require(binding_json_bytes is not None, "observer_process_binding_missing")
    result.update(observe(parse_object(observation_json_bytes), parse_object(binding_json_bytes), command, tag))
    result["observation_sha256"] = sha(observation_json_bytes)
    result["binding_sha256"] = sha(binding_json_bytes)
    result["witness_state"] = "complete" if result["observation_complete"] else "incomplete"
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("raw", "command"):
        parser.add_argument("--" + name, required=True, type=Path)
    for name in ("observation", "binding"):
        parser.add_argument("--" + name, type=Path)
    parser.add_argument("--platform", required=True, choices=PLATFORMS)
    parser.add_argument("--route", required=True, choices=("local", "luna", "gemini"))
    parser.add_argument("--tag", required=True)
    args = parser.parse_args()
    try:
        result = verify(
            args.raw.read_bytes(), args.command.read_bytes(),
            args.observation.read_bytes() if args.observation is not None else None,
            args.binding.read_bytes() if args.binding is not None else None,
            platform=args.platform, route=args.route, tag=args.tag,
        )
    except (OSError, ValueError, KeyError, TypeError):
        print(json.dumps({"witness_state": "rejected"}))
        return 2
    print(json.dumps(result, indent=2))
    return 0 if result["observation_complete"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
