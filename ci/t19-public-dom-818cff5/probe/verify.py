"""Replay original five-task public DOM witnesses without starting a browser."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import struct
from urllib.parse import urlsplit, urlunsplit

SOURCE = "818cff58f1db11a4ad80440168cd6987c4cea61c"
TREE = "a83a674f10d9f9527a5e733b73ace7a9232b3787"
CORPUS_SHA = "3f248b8a690b5009596c776561bd2f8498c13b493464079f8d2f2f2e41af0b04"
CHROME = {
    "linux": "eee6647fcd39aee31cbc3e343fc9bf36193baf72d7d984bd6cbf4d131711fcf9",
    "macos": "8ea845f35af88a28249d24ec69fd0822a9d1cba79a6f351ae4e26d16dab7e7cb",
}
NATIVE = {"linux": ("linux", "x64"), "macos": ("darwin", "arm64")}


def require(condition, code):
    if not condition:
        raise ValueError(code)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def without_fragment(url):
    value = urlsplit(url)
    return urlunsplit((value.scheme, value.netloc, value.path, value.query, ""))


def clean_label(value):
    return re.sub(r"\s+", " ", re.sub(r"[¶#]$", "", value)).strip()


def verify_case(task, row, files, selected):
    require(row["status"] == "PASS_NATIVE_PUBLIC_DOCUMENTATION_DOM", "native_task_incomplete")
    require(row["source_commit"] == SOURCE and row["source_tree"] == TREE, "wrong_candidate")
    require(row["nativePlatform"] == selected and row["attempt"] == 1, "wrong_native_attempt")
    require(row["id"] == task["id"] and row["startUrl"] == task["startUrl"]
            and row["expectedFinalUrl"] == task["finalUrl"], "task_identity_changed")
    require(row["providerCalls"] == row["modelCalls"] == row["paidCalls"] == 0
            and row["pairedScoring"] is False and row["externalEffect"] == "unknown", "scope_claim_changed")
    require(row["chromeExited"] is row["profileRemoved"] is True
            and row["ownedProfileProcessesRemaining"] == [], "owned_cleanup_incomplete")
    args = row["chromeArgs"]
    expected = ["--headless=new", "--remote-debugging-port=0", "--remote-debugging-address=127.0.0.1",
                "--user-data-dir=" + row["profile"], "--no-first-run", "--no-default-browser-check",
                "--lang=en-US", "--window-size=900,700", "about:blank"]
    require(args == expected, "chrome_arguments_changed")
    keys = ["LANG", "PATH", "TMPDIR", "TZ"]
    if selected == "linux":
        keys = ["HOME", *keys]
    require(row["childEnvironmentKeys"] == keys, "chrome_environment_changed")
    require(row["browserVersion"]["product"] == "Chrome/160.0.8195.19", "chrome_version_changed")
    require(row["inputEvents"] == ["mousePressed", "mouseReleased"], "duplicate_or_missing_click")
    commands = row["commands"]
    require(commands.count("Input.dispatchMouseEvent") == 3 and commands.count("Page.navigate") == 1,
            "input_dispatch_count_changed")
    require(commands.count("Page.captureScreenshot") == 1 and commands.count("Browser.close") == 1,
            "screenshot_or_close_count_changed")
    allowed = {"Browser.getVersion", "Page.enable", "Network.enable", "Page.navigate", "Runtime.evaluate",
               "DOM.getDocument", "DOM.requestNode", "DOM.scrollIntoViewIfNeeded", "DOM.getBoxModel",
               "Runtime.callFunctionOn", "Input.dispatchMouseEvent", "Page.captureScreenshot", "Browser.close"}
    require(set(commands) <= allowed, "unexpected_cdp_command")
    start, final, anchor = row["startSnapshot"], row["finalSnapshot"], row["chosenAnchor"]
    require(without_fragment(start["url"]) == task["startUrl"], "start_url_drift")
    require(anchor in start["links"] and anchor["visible"] is True, "hidden_or_unobserved_anchor")
    require(anchor["download"] is anchor["inlineHandler"] is False and anchor["target"] in ("", "_self"),
            "anchor_semantics_changed")
    require(without_fragment(anchor["href"]) == task["finalUrl"]
            and clean_label(anchor["text"]).casefold() in [x.casefold() for x in task["linkLabels"]],
            "anchor_target_changed")
    binding = row["preInputAnchorBinding"]
    require(binding["connected"] is binding["rendered"] is binding["hitBound"] is True
            and binding["download"] is binding["inlineHandler"] is False
            and binding["target"] in ("", "_self")
            and without_fragment(binding["href"]) == task["finalUrl"], "pre_input_anchor_binding_changed")
    require(all(isinstance(binding["point"][axis], (int, float)) and binding["point"][axis] >= 0
                for axis in ("x", "y")), "pre_input_point_invalid")
    require(without_fragment(final["url"]) == task["finalUrl"] and final["readyState"] == "complete",
            "final_url_or_readiness_drift")
    require(task["heading"] in final["h1"], "final_heading_drift")
    require(final["bodyMarkers"] == [{"marker": x, "present": True} for x in task["bodyMarkers"]],
            "final_markers_drift")
    for snapshot in (start, final):
        require(isinstance(snapshot["bodySha256"], str) and re.fullmatch(r"[a-f0-9]{64}", snapshot["bodySha256"])
                and isinstance(snapshot["bodyLength"], int) and snapshot["bodyLength"] > 200
                and snapshot["bodyHashScope"] == "recorded_by_probe_from_visible_body", "body_hash_or_length_changed")
        require(isinstance(snapshot["navigatorLanguage"], str) and snapshot["navigatorLanguage"]
                and isinstance(snapshot["navigatorLanguages"], list) and snapshot["navigatorLanguages"]
                and isinstance(snapshot["timezone"], str) and snapshot["timezone"], "environment_missing")
    matched = final["markerEvidence"]
    require([x["marker"] for x in matched] == task["bodyMarkers"], "marker_evidence_identity_changed")
    require(all(isinstance(x["offset"], int) and 0 <= x["offset"] < final["bodyLength"]
                and isinstance(x["context"], str) and len(x["context"]) <= len(x["marker"]) + 120
                and x["marker"] in x["context"] for x in matched), "marker_claim_not_in_bounded_evidence")
    viewport = final["viewport"]
    require(all(isinstance(viewport[x], (int, float)) and viewport[x] > 0
                for x in ("innerWidth", "innerHeight", "devicePixelRatio")), "viewport_missing")
    png = files["final-viewport.png"]
    require(png.startswith(b"\x89PNG\r\n\x1a\n") and png[12:16] == b"IHDR", "screenshot_invalid")
    width, height = struct.unpack(">II", png[16:24])
    require(width == round(viewport["innerWidth"] * viewport["devicePixelRatio"])
            and height == round(viewport["innerHeight"] * viewport["devicePixelRatio"]), "screenshot_geometry_changed")
    require(sha(png) == row["screenshotSha256"] and sha(files["chrome.stderr"]) == row["chromeStderrSha256"],
            "retained_media_hash_changed")
    documents = row["documentNavigation"]
    require(any(x["event"] == "document_request" and without_fragment(x["url"]) == task["startUrl"]
                for x in documents), "initial_document_request_missing")
    require(all(x["method"] == "GET" for x in documents if x["event"] == "document_request"),
            "unexpected_document_method")
    methods = row["httpSummary"]["requestMethods"]
    resources = row["httpSummary"]["resourceTypes"]
    require(methods.get("GET", 0) >= 1 and resources.get("Document", 0) >= 1
            and all(isinstance(v, int) and v >= 0 for v in [*methods.values(), *resources.values()])
            and sum(methods.values()) == sum(resources.values()), "http_summary_invalid")
    return {"id": task["id"], "finalUrl": final["url"], "visibleH1": final["h1"],
            "anchorText": anchor["text"], "nativeClickPairs": 1,
            "language": final["navigatorLanguage"], "languages": final["navigatorLanguages"],
            "timezone": final["timezone"], "viewport": viewport, "httpSummary": row["httpSummary"],
            "bodySha256": final["bodySha256"], "bodyHashScope": final["bodyHashScope"], "markerEvidence": matched, "screenshotSha256": row["screenshotSha256"],
            "ownedProfileClosed": True}


def verify(root, corpus_path, selected, chrome_sha):
    require(root.is_dir() and not root.is_symlink(), "evidence_root_invalid")
    corpus_raw = corpus_path.read_bytes()
    require(sha(corpus_raw) == CORPUS_SHA, "corpus_changed")
    require(chrome_sha == CHROME[selected], "chrome_pin_changed")
    expected = json.loads(corpus_raw)["tasks"]
    paths = [p for p in root.rglob("*") if p.is_file() or p.is_symlink()]
    expected_paths = {"verification.json"} | {
        task["id"] + "/" + filename for task in expected
        for filename in ("evidence.json", "final-viewport.png", "chrome.stderr")}
    require({str(p.relative_to(root)) for p in paths} == expected_paths, "retained_file_set_changed")
    require(0 < len(paths) <= 65 and all(not p.is_symlink() for p in paths), "retained_inventory_invalid")
    require(sum(p.stat().st_size for p in paths) <= 64 * 1024 * 1024
            and all(p.stat().st_size <= 16 * 1024 * 1024 for p in paths), "retained_bytes_exceeded")
    summary = json.loads((root / "verification.json").read_bytes())
    require(summary["source_commit"] == SOURCE and summary["source_tree"] == TREE, "summary_candidate_changed")
    require(summary["status"] == "PASS_FIVE_NATIVE_PUBLIC_DOCUMENTATION_TARGETS", "suite_incomplete")
    require((summary["platform"], summary["architecture"]) == NATIVE[selected]
            and summary["nativePlatform"] == selected, "summary_native_platform_changed")
    require(summary["corpusSha256"] == CORPUS_SHA and summary["chromeBinarySha256"] == chrome_sha,
            "summary_inputs_changed")
    require(int(summary["node"].split(".")[0].lstrip("v")) >= 22, "node_version_changed")
    require(summary["foreignChromePreserved"] is summary["profileCleanupPassed"] is True, "suite_cleanup_failed")
    before, after = summary["foreignPrimaryChromeBefore"], summary["foreignPrimaryChromeAfter"]
    require(all(item in after for item in before), "foreign_chrome_changed")
    require(summary["externalProviderCalls"] == summary["paidCalls"] == summary["modelCalls"]
            == summary["pairedScoredRuns"] == summary["mcpStarts"] == 0, "unexpected_model_or_score")
    require(summary["externalEffectOracle"] == "unknown"
            and summary["environmentParity"] == "PENDING_MATCHED_REAL_CLIENTS", "readiness_scope_changed")
    require([task["id"] for task in expected] == [item["id"] for item in summary["tasks"]], "task_inventory_changed")
    results = []
    for task, reference in zip(expected, summary["tasks"]):
        case_root = root / task["id"]
        body = (case_root / "evidence.json").read_bytes()
        row = json.loads(body)
        require(sha(body) == reference["evidenceSha256"] and reference["status"] == row["status"]
                and reference["error"] is None, "task_summary_binding_changed")
        files = {p.name: p.read_bytes() for p in case_root.iterdir() if p.is_file()}
        results.append(verify_case(task, row, files, selected))
    return {"status": "PASS_INDEPENDENT_FIVE_NATIVE_PUBLIC_DOM_WITNESSES", "source_commit": SOURCE,
            "source_tree": TREE, "native_platform": selected, "corpus_sha256": CORPUS_SHA,
            "chrome_binary_sha256": chrome_sha, "tasks": results, "confirmed_targets": 5,
            "evidence_files_sha256": {str(p.relative_to(root)): sha(p.read_bytes()) for p in sorted(paths)},
            "environment_parity": "PENDING_MATCHED_REAL_CLIENTS", "external_effect_oracle": "unknown",
            "paid_calls": 0, "provider_calls": 0, "mcp_starts": 0, "scored_t19_trials": 0}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--corpus", type=Path, required=True)
    parser.add_argument("--platform", choices=NATIVE, required=True)
    parser.add_argument("--chrome-sha256", required=True)
    args = parser.parse_args()
    print(json.dumps(verify(args.evidence, args.corpus, args.platform, args.chrome_sha256), indent=2))
