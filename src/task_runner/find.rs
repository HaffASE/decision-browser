//! Limit the provider's view without changing the snapshot behind an action.
use super::{BrowserResult, MatrixPage, private_text, reject};
use serde_json::{Value, json};

const MAX_FIND_BYTES: usize = 3072;
const VIEWPORT_PREFIX: usize = 800;

fn project_matches(result: &Value) -> BrowserResult<Vec<Value>> {
    let matches = result["matches"].as_array().ok_or("observation_failed")?;
    if matches.len() > 6
        || !matches!(result["coverage"].as_str(), Some("complete" | "partial"))
        || !result["truncated"].is_boolean()
    {
        return reject("observation_failed");
    }
    matches
        .iter()
        .map(|item| {
            let text = item["text"].as_str().ok_or("observation_failed")?;
            if !matches!(
                item["kind"].as_str(),
                Some("row" | "item" | "paragraph" | "heading")
            ) || text.trim().is_empty()
                || text.chars().count() > 320
                || !item["raw"].is_string()
                || !item["normalized"].is_string()
            {
                return reject("observation_failed");
            }
            // Raw windows include privacy margins on either side. Never forward them.
            Ok(json!({"kind":item["kind"], "text":text}))
        })
        .collect()
}

pub(super) fn check_request(view: &Value, bytes: &[u8], blocked: &[String]) -> BrowserResult<()> {
    private_text(view, blocked)?;
    let serialized = std::str::from_utf8(bytes)?;
    if blocked.iter().any(|s| serialized.contains(s)) {
        return reject("privacy_blocked");
    }
    Ok(())
}

pub(super) fn project(
    base: Value,
    observation: &Value,
    remaining: usize,
    calls_left: usize,
    blocked: &[String],
    encode: impl Fn(&Value) -> BrowserResult<Vec<u8>>,
) -> BrowserResult<Value> {
    // Check every original candidate, including those the final budget will drop.
    private_text(observation, blocked)?;
    let mut matches = project_matches(observation)?;
    let base_bytes = encode(&base)?;
    let ceiling = remaining.min(base_bytes.len().max(remaining / calls_left));
    let mut state = base.clone();
    if !matches.is_empty() {
        let text = base["page"]["text"].as_str().ok_or("observation_failed")?;
        if text.len() > VIEWPORT_PREFIX {
            state["page"]["text"] = json!(&text[..text.floor_char_boundary(VIEWPORT_PREFIX)]);
            state["page"]["text_truncated"] = json!(true);
        }
    }
    let scope = if MatrixPage::find_viewport_only() {
        "viewport"
    } else {
        "loaded_document"
    };
    let mut truncated = observation["truncated"] == true;
    loop {
        state["find"] = json!({
            "scope":scope, "coverage":observation["coverage"], "truncated":truncated,
            "matches":matches,
        });
        if truncated || observation["coverage"] == "partial" {
            state["find_instruction"] =
                json!("Search is incomplete. Missing text may still be present.");
        }
        if serde_json::to_vec(&state["find"])?.len() <= MAX_FIND_BYTES {
            let bytes = encode(&state)?;
            check_request(&state, &bytes, blocked)?;
            if bytes.len() <= ceiling {
                return Ok(state);
            }
        }
        // Omit the optional projection entirely rather than reporting a false miss.
        if matches.len() <= 1 {
            check_request(&base, &base_bytes, blocked)?;
            return Ok(base);
        }
        matches.pop();
        truncated = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> Value {
        json!({"page":{"url":"https://example.test", "text":format!("{}🦀{}", "a".repeat(799), "b".repeat(600))},
            "recent_actions":["Show details"], "form_instruction":"Keep priorities",
            "earlier_page_observations":["Earlier"]})
    }

    fn observation(entries: &[&str]) -> Value {
        json!({"coverage":"complete", "truncated":false, "matches":entries.iter().map(|text|
            json!({"kind":"row","text":text,"raw":"margin","normalized":"normalized margin"})).collect::<Vec<_>>()})
    }

    fn encode(value: &Value) -> BrowserResult<Vec<u8>> {
        Ok(serde_json::to_vec(
            &json!({"input":value.to_string(), "choices":["Keep","Cancel"]}),
        )?)
    }

    #[test]
    fn find_includes_only_public_fields_and_keeps_the_history_and_form() {
        let base = state();
        let shown = project(
            base.clone(),
            &observation(&["Shipping | £4"]),
            8192,
            4,
            &[],
            encode,
        )
        .unwrap();
        assert_eq!(shown["page"]["text"], "a".repeat(799));
        assert_eq!(shown["page"]["text_truncated"], true);
        assert_eq!(
            shown["find"]["matches"],
            json!([{"kind":"row","text":"Shipping | £4"}])
        );
        assert!(!shown.to_string().contains("margin"));
        for key in [
            "recent_actions",
            "form_instruction",
            "earlier_page_observations",
        ] {
            assert_eq!(shown[key], base[key]);
        }
    }

    #[test]
    fn find_empty_and_incomplete_observations_preserve_viewport() {
        for coverage in ["complete", "partial"] {
            let mut observed = observation(&[]);
            observed["coverage"] = json!(coverage);
            let shown = project(state(), &observed, 8192, 2, &[], encode).unwrap();
            assert_eq!(shown["page"], state()["page"]);
            assert_eq!(shown["find"]["coverage"], coverage);
            assert_eq!(shown["find_instruction"].is_string(), coverage == "partial");
        }
    }

    #[test]
    fn find_respects_both_budgets_and_never_converts_a_hit_to_a_miss() {
        let item = "🚀".repeat(320);
        let obs = observation(&[&item, &item, &item]);
        let shown = project(state(), &obs, 20000, 1, &[], encode).unwrap();
        assert_eq!(shown["find"]["matches"].as_array().unwrap().len(), 2);
        assert!(serde_json::to_vec(&shown["find"]).unwrap().len() <= MAX_FIND_BYTES);
        assert_eq!(shown["find"]["truncated"], true);
        let limit = encode(&shown).unwrap().len() - 1;
        for (remaining, calls) in [(limit, 1), (limit * 3, 3)] {
            let first = project(state(), &obs, remaining, calls, &[], encode).unwrap();
            assert_eq!(first["find"]["matches"].as_array().unwrap().len(), 1);
            assert!(encode(&first).unwrap().len() <= limit);
        }
        assert_eq!(
            project(state(), &obs, 1024, 1, &[], encode).unwrap(),
            state()
        );
    }

    #[test]
    fn find_checks_privacy_even_for_omitted_candidates_and_serialized_bytes() {
        let mut obs = observation(&["Price", "Other"]);
        obs["matches"][1]["raw"] = json!("raw secret");
        for literal in ["secret", "normalized margin", "priorities", "Cancel"] {
            assert_eq!(
                project(state(), &obs, 1, 1, &[literal.to_string()], encode)
                    .unwrap_err()
                    .to_string(),
                "privacy_blocked"
            );
        }
    }

    #[test]
    fn find_malformed_data_never_becomes_an_empty_result() {
        let mut obs = observation(&["Item"]);
        obs["matches"][0]["normalized"] = Value::Null;
        for bad in [
            obs,
            json!({}),
            observation(&[""]),
            observation(&[&"x".repeat(321)]),
        ] {
            assert_eq!(
                project(state(), &bad, 8192, 1, &[], encode)
                    .unwrap_err()
                    .to_string(),
                "observation_failed"
            );
        }
    }

    #[test]
    fn find_budget_fallback_rechecks_the_restored_wire_request() {
        let mut base = state();
        base["page"]["text"] = json!(format!("{}a\"b", "x".repeat(900)));
        // This escaped spelling occurs only on the wire and outside the prefix.
        let blocked = [r#"a\\\"b"#.to_string()];
        assert!(
            String::from_utf8(encode(&base).unwrap())
                .unwrap()
                .contains(&blocked[0])
        );
        let error = project(base, &observation(&["Price"]), 100, 1, &blocked, encode).unwrap_err();
        assert_eq!(error.to_string(), "privacy_blocked");
    }
}
