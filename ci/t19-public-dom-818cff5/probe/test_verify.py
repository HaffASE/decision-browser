"""Offline corruption tests. All in-memory rows here are synthetic unit fixtures."""
import base64
from copy import deepcopy
import json
from pathlib import Path
import tempfile
import unittest

import verify

CORPUS = Path(__file__).with_name("public-tasks.json")
PNG = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+/l3sAAAAASUVORK5CYII=")


def sample(task, selected="linux"):
    text = ("Synthetic unit body " * 20 + " ".join(task["bodyMarkers"])).encode()
    anchor = {"href": task["finalUrl"], "rawHref": task["finalUrl"], "text": task["linkLabels"][0],
              "visible": True, "download": False, "inlineHandler": False, "target": ""}
    profile = "/tmp/db-t19-dom-UNIT/profile"
    snapshot = {"readyState": "complete", "bodyMarkers": [{"marker": x, "present": True} for x in task["bodyMarkers"]],
                "bodyLength": len(text), "bodySha256": verify.sha(text), "h1": [task["heading"]],
                "navigatorLanguage": "en-US", "navigatorLanguages": ["en-US", "en"], "timezone": "UTC",
                "viewport": {"innerWidth": 1, "innerHeight": 1, "devicePixelRatio": 1},
                "bodyHashScope": "recorded_by_probe_from_visible_body",
                "markerEvidence": [{"marker": x, "offset": 0, "context": x} for x in task["bodyMarkers"]]}
    start = {**snapshot, "url": task["startUrl"], "links": [anchor]}
    final = {**snapshot, "url": task["finalUrl"], "links": []}
    row = {"status": "PASS_NATIVE_PUBLIC_DOCUMENTATION_DOM", "source_commit": verify.SOURCE,
           "source_tree": verify.TREE, "nativePlatform": selected, "attempt": 1, "id": task["id"],
           "startUrl": task["startUrl"], "expectedFinalUrl": task["finalUrl"], "providerCalls": 0,
           "modelCalls": 0, "paidCalls": 0, "pairedScoring": False, "externalEffect": "unknown",
           "chromeExited": True, "profileRemoved": True, "ownedProfileProcessesRemaining": [], "profile": profile,
           "chromeArgs": ["--headless=new", "--remote-debugging-port=0", "--remote-debugging-address=127.0.0.1",
                          "--user-data-dir=" + profile, "--no-first-run", "--no-default-browser-check",
                          "--lang=en-US", "--window-size=900,700", "about:blank"],
           "childEnvironmentKeys": ["HOME", "LANG", "PATH", "TMPDIR", "TZ"] if selected == "linux"
                                   else ["LANG", "PATH", "TMPDIR", "TZ"],
           "browserVersion": {"product": "Chrome/160.0.8195.19"}, "inputEvents": ["mousePressed", "mouseReleased"],
           "commands": ["Page.navigate", "Input.dispatchMouseEvent", "Input.dispatchMouseEvent",
                        "Input.dispatchMouseEvent", "Page.captureScreenshot", "Browser.close"],
           "startSnapshot": start, "finalSnapshot": final, "chosenAnchor": anchor,
           "preInputAnchorBinding": {"connected": True, "rendered": True, "hitBound": True,
                                     "download": False, "inlineHandler": False, "target": "",
                                     "href": task["finalUrl"], "point": {"x": 0, "y": 0}},
           "screenshotSha256": verify.sha(PNG), "chromeStderrSha256": verify.sha(b""),
           "documentNavigation": [{"event": "document_request", "method": "GET", "url": task["startUrl"]}],
           "httpSummary": {"requestMethods": {"GET": 1}, "resourceTypes": {"Document": 1}}}
    files = {"final-viewport.png": PNG, "chrome.stderr": b""}
    return row, files


class WitnessChecks(unittest.TestCase):
    def setUp(self):
        self.task = json.loads(CORPUS.read_bytes())["tasks"][0]
        self.row, self.files = sample(self.task)

    def reject(self, code):
        with self.assertRaisesRegex(ValueError, code):
            verify.verify_case(self.task, self.row, self.files, "linux")

    def test_all_five_targets_on_both_native_platform_schemas(self):
        self.assertEqual(verify.sha(CORPUS.read_bytes()), verify.CORPUS_SHA)
        for task in json.loads(CORPUS.read_bytes())["tasks"]:
            for selected in verify.NATIVE:
                row, files = sample(task, selected)
                self.assertEqual(verify.verify_case(task, row, files, selected)["nativeClickPairs"], 1)

    def test_original_hidden_duplicate_is_rejected(self):
        self.row["chosenAnchor"]["visible"] = False
        self.reject("hidden_or_unobserved_anchor")

    def test_cover_at_click_point_is_rejected(self):
        self.row["preInputAnchorBinding"]["hitBound"] = False
        self.reject("pre_input_anchor_binding_changed")

    def test_target_change_before_input_is_rejected(self):
        self.row["preInputAnchorBinding"]["target"] = "_blank"
        self.reject("pre_input_anchor_binding_changed")

    def test_anchor_hidden_after_scroll_is_rejected(self):
        self.row["preInputAnchorBinding"]["rendered"] = False
        self.reject("pre_input_anchor_binding_changed")

    def test_repeat_click_cannot_be_reported_as_one(self):
        self.row["inputEvents"] *= 2
        self.reject("duplicate_or_missing_click")

    def test_extra_native_dispatch_is_rejected(self):
        self.row["commands"].append("Input.dispatchMouseEvent")
        self.reject("input_dispatch_count_changed")

    def test_final_query_is_not_normalized_away(self):
        self.row["finalSnapshot"]["url"] += "?different=1"
        self.reject("final_url_or_readiness_drift")

    def test_heading_change_is_rejected(self):
        self.row["finalSnapshot"]["h1"] = ["Other page"]
        self.reject("final_heading_drift")

    def test_marker_boolean_cannot_replace_bounded_match(self):
        self.row["finalSnapshot"]["markerEvidence"][0]["context"] = "Different visible text"
        self.reject("marker_claim_not_in_bounded_evidence")

    def test_missing_body_hash_is_rejected(self):
        self.row["finalSnapshot"]["bodySha256"] = "invalid"
        self.reject("body_hash_or_length_changed")

    def test_screenshot_geometry_binds_viewport(self):
        self.row["finalSnapshot"]["viewport"]["innerWidth"] = 2
        self.reject("screenshot_geometry_changed")

    def test_cleanup_or_profile_reuse_fails(self):
        self.row["ownedProfileProcessesRemaining"] = [123]
        self.reject("owned_cleanup_incomplete")

    def test_browser_security_argument_change_fails(self):
        self.row["chromeArgs"].insert(0, "--no-sandbox")
        self.reject("chrome_arguments_changed")

    def test_public_effect_confirmation_fails(self):
        self.row["externalEffect"] = "verified"
        self.reject("scope_claim_changed")

    def test_incomplete_observer_cannot_pass(self):
        self.row["status"] = "INCOMPLETE"
        self.reject("native_task_incomplete")

    def test_other_candidate_or_attempt_cannot_pass(self):
        self.row["source_commit"] = "a" * 40
        self.reject("wrong_candidate")
        self.row["source_commit"] = verify.SOURCE
        self.row["attempt"] = 2
        self.reject("wrong_native_attempt")

    def test_changed_browser_environment_fails(self):
        self.row["childEnvironmentKeys"].append("API_KEY")
        self.reject("chrome_environment_changed")

    def test_non_get_document_is_rejected(self):
        self.row["documentNavigation"][0]["method"] = "POST"
        self.reject("unexpected_document_method")


if __name__ == "__main__":
    unittest.main()
