//! Inspect the payload the local Decisions endpoint actually receives.
use super::*;

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn find_never_sends_light_text_projected_through_a_closed_slot() {
    let page = Page::new(
        r#"<!doctype html><label><input type="checkbox">Details</label>
        <div style="margin-top:220vh">Shipping CLOSED_SLOT_CANARY</div>
        <script>document.querySelector('div').attachShadow({mode:'closed'}).innerHTML =
        '<section aria-hidden="true" inert><slot></slot></section>';</script>"#,
    );
    let adapter = Adapter::priorities(vec!["Check \"Details\""]);
    let mut client = adapter.client();
    let mut request = page.request("Inspect delivery details.", json!({}));
    request["find"] = json!("shipping");
    request["checks"] = json!([]);
    let result = run(&mut client, request, &[]).result;
    let calls = adapter.decisions.lock().unwrap();
    assert_eq!(calls.len(), 2, "{result}");
    assert!(
        !calls
            .iter()
            .any(|call| call.to_string().contains("CLOSED_SLOT_CANARY"))
    );
    assert!(calls[1]["request"]["state"]["page"].get("find").is_none());
    assert!(!result.to_string().contains("CLOSED_SLOT_CANARY"));
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn find_checks_wire_privacy_even_when_a_closed_slot_suppresses_search() {
    let page = Page::new(
        r#"<!doctype html><label><input type="checkbox">Details</label>
        <p hidden>visible a"b</p>
        <div style="margin-top:220vh">Shipping 72</div>
        <script>
            document.querySelector('div').attachShadow({mode:'closed'}).innerHTML = '<slot></slot>';
            document.querySelector('input').onchange = () => document.querySelector('p').hidden = false;
        </script>"#,
    );
    let adapter = Adapter::priorities(vec!["Check \"Details\""]);
    let mut client = adapter.client();
    let mut request = page.request("Inspect delivery details.", json!({}));
    request["find"] = json!("shipping");
    request["checks"] = json!([]);
    request["privacy"] = json!({"blocked_literals":[r#"visible a\"b"#]});
    let result = run(&mut client, request, &[]).result;
    assert_eq!(result["reason"], "privacy_blocked", "{result}");
    assert_eq!(adapter.decisions.lock().unwrap().len(), 1);
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn find_blocks_private_offscreen_context_before_the_next_request() {
    // Check collapsed and raw inline text, then a literal crossing the
    // excerpt edge whose final 200 NFC syllables occupy 600 source units.
    let inline = "<span>PRIV</span>ATE   TERM";
    let jamo = "각".repeat(200);
    let syllables = "각".repeat(200);
    for (prefix, tail, blocked) in [
        (0, inline.to_owned(), "PRIVATE TERM".to_owned()),
        (309, inline.to_owned(), "PRIVATE   TERM".to_owned()),
        (308, format!("secret{jamo}"), format!("secret{syllables}")),
        (308, format!("SECRET{jamo}"), format!("SECRET{syllables}")),
        (308, format!("SECRET{jamo}"), format!("secret{syllables}")),
    ] {
        let page = Page::new(&format!(
            r#"<!doctype html><label><input type="checkbox">Details</label>
            <p style="margin-top:200vh">Price {}{tail}</p>"#,
            "a".repeat(prefix)
        ));
        let adapter = Adapter::priorities(vec!["Check \"Details\""]);
        let mut client = adapter.client();
        let mut request = page.request("Inspect the shipping details.", json!({}));
        request["find"] = json!("price");
        request["checks"] = json!([]);
        request["privacy"] = json!({"blocked_literals":[blocked]});
        let result = run(&mut client, request, &[]).result;
        assert_eq!(result["reason"], "privacy_blocked", "{result}");
        assert_eq!(result["usage"]["calls"], 1);
        assert_eq!(result["usage"]["steps"], 1);
        let calls = adapter.decisions.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert!(calls[0]["request"]["state"]["page"].get("find").is_none());
        for literal in ["PRIVATE", "SECRET", "secret"] {
            assert!(!calls[0].to_string().contains(literal));
            assert!(!result.to_string().contains(literal));
        }
        assert_eq!(result["artifact_ids"], json!([]));
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn find_reobserves_once_and_never_dispatches_a_stale_decision() {
    for change_again in [false, true] {
        let page = Page::new(
            r#"<!doctype html>
            <label><input type="checkbox" id="details">Details</label>
            <label><input type="checkbox" id="standard">Standard</label>
            <label><input type="checkbox" id="pickup">Pickup</label>
            <p id="status">Pending</p>
            <p id="rate" style="margin-top:200vh" hidden>Shipping $0</p>
            <script>
            document.addEventListener('change', e => {
                if (e.target.id === 'details') document.querySelector('#rate').hidden = false;
                if (e.target.id === 'pickup') document.querySelector('#status').textContent = 'Complete';
                fetch('/event', {method:'POST',body:JSON.stringify(e.target.id)});
            });
            </script>"#,
        );
        let temporary =
            std::env::temp_dir().join(format!("find-stale-{}-{change_again}", std::process::id()));
        std::fs::create_dir(&temporary).unwrap();
        let profile = temporary.clone();
        let url = format!("{}/", page.server.url);
        let mut call = 0;
        let adapter = Adapter::with_request(move |request, options| {
            call += 1;
            let state = &request["state"]["page"];
            let prefix = if call == 1 {
                assert!(state.get("find").is_none());
                "Check \"Details\""
            } else {
                assert!(call <= 3, "unexpected extra call {call}");
                let rate = if call == 2 {
                    "Shipping $0"
                } else {
                    "Shipping $8"
                };
                let matches = &state["find"]["matches"];
                assert_eq!(matches.as_array().unwrap().len(), 1, "{state}");
                assert_eq!(matches[0]["text"], rate);
                assert_eq!(matches[0].as_object().unwrap().len(), 2);
                assert!(!state["page"]["text"].as_str().unwrap().contains(rate));
                if call == 2 || change_again {
                    // Keep URL, controls, and viewport text identical to the
                    // observed state while invalidating only the offscreen fact.
                    let new_rate = if call == 2 { 8 } else { 10 };
                    evaluate_owned_chrome(
                        &profile,
                        &url,
                        &format!(
                            "document.querySelector('#rate').textContent='Shipping ${new_rate}'; true"
                        ),
                    );
                }
                if call == 2 {
                    "Check \"Standard\""
                } else {
                    "Check \"Pickup\""
                }
            };
            options
                .iter()
                .position(|(_, label)| label.starts_with(prefix))
                .unwrap_or_else(|| panic!("{prefix}: {options:?}"))
        });
        let mut client = adapter.client_with_tmpdir(Some(&temporary));
        let mut request = page.request(
            "Show details. Use standard shipping if free, otherwise use pickup.",
            json!({}),
        );
        request["find"] = json!("shipping");
        request["limits"]["max_provider_calls"] = json!(4);
        let observed = run(&mut client, request, &[]);
        assert_eq!(observed.result["usage"]["calls"], 3, "{}", observed.result);
        assert_eq!(adapter.decisions.lock().unwrap().len(), 3);
        assert!(!observed.result.to_string().contains("Shipping $"));
        let events = page.events.lock().unwrap().clone();
        if change_again {
            assert_eq!(observed.result["reason"], "action_outcome_unknown");
            assert_eq!(observed.result["usage"]["steps"], 1);
            assert_eq!(events, [json!("details")]);
        } else {
            assert_verified(&mut client, &observed);
            assert_eq!(observed.result["usage"]["steps"], 2);
            assert_eq!(events, [json!("details"), json!("pickup")]);
        }
        drop(client);
        std::fs::remove_dir_all(temporary).unwrap();
    }
}
