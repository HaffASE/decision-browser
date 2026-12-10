"""Pure comparison criteria copied unchanged from the frozen native case module."""
import json
from urllib.parse import urlsplit

TIMING_FIELDS = ("snapshot_ms", "actions_ms", "decide_ms", "act_ms", "wait_ms",
                 "overhead_ms", "total_ms", "latency_ms")


def comparison_view(report):
    """Remove only declared scheduling/identity fields; preserve semantic result fields."""
    result = json.loads(json.dumps(report["native_result"]))
    if result is None:
        raise ValueError("native result missing")
    for name in ("run_id", "elapsed_ms", "speculations", "prefetched"):
        result.pop(name, None)
    for step in result["steps"]:
        for name in (*TIMING_FIELDS, "prefetched"):
            step.pop(name, None)
    origin = "http://" + urlsplit(report["start_url"]).netloc
    def normalize(value):
        if isinstance(value, str):
            return value.replace(origin, "http://owned-loopback")
        if isinstance(value, list):
            return [normalize(row) for row in value]
        if isinstance(value, dict):
            return {key: normalize(row) for key, row in value.items()}
        return value
    return normalize(result)


def compare_below(stock, metered):
    checks = {"stock_case_passed": stock["status"] == "PASS_NATIVE_DIAGNOSTIC_CASE",
              "metered_case_passed": metered["status"] == "PASS_NATIVE_DIAGNOSTIC_CASE",
              "exact_case_kinds": stock["case_kind"] == "stock_below" and metered["case_kind"] == "metered_below",
              "same_semantic_native_result": comparison_view(stock) == comparison_view(metered),
              "same_independent_page_effect_counts": stock["fixture_after"]["page_gets"] == metered["fixture_after"]["page_gets"]}
    return {"status": "PASS_NATIVE_DIAGNOSTIC_COMPARISON" if all(checks.values()) else "FAIL_NATIVE_DIAGNOSTIC_COMPARISON",
            "assertions": checks, "omitted_top_fields": ["run_id", "elapsed_ms", "speculations", "prefetched"],
            "omitted_step_fields": [*TIMING_FIELDS, "prefetched"], "normalized": "owned loopback origin only",
            "scope": "Native below-cap diagnostic parity only. No shared engine counter or full T19 claim."}
