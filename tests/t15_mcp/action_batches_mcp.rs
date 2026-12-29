use super::*;

fn client(adapter: &Adapter, mode: &str) -> Client {
    adapter.configured_client(None, None, Some(mode))
}

// Log the real request reaching the application, even if the browser never
// receives the response. Inputs do not generate extra traffic on a clean run.
fn form(contents: &str, script: &str) -> Page {
    let html = format!(
        r#"<!doctype html><link rel="icon" href="data:,"><form method="post" action="/save">{contents}
        <button id="save">Save</button></form><p id="status">Pending</p>
        <script>{script}</script>"#
    );
    let events = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&events);
    let server = Loopback::serve(move |path, body| {
        let response = match path {
            "/" => html.clone(),
            "/favicon.ico" => String::new(),
            _ => {
                recorded
                    .lock()
                    .unwrap()
                    .push(json!([path, std::str::from_utf8(body).unwrap()]));
                "<p id=status>Complete</p>".into()
            }
        };
        ("text/html; charset=utf-8".to_owned(), response)
    });
    Page { server, events }
}

fn fields(n: usize, script: &str) -> (Page, Value) {
    let mut inputs = String::new();
    let mut values = json!({});
    for i in 0..n {
        inputs.push_str(&format!(
            r#"<label>Field {i}<input required id="f{i}" name="f{i}"></label><br>"#
        ));
        values[format!("Field {i}")] = json!(format!("privateMarker{i}"));
    }
    let page = form(&inputs, script);
    let task = page.request("Fill the supplied required fields and save", values);
    (page, task)
}

fn prefer_batch() -> Adapter {
    Adapter::new(|options| {
        ["Batch ", "Fill ", "Submit ", "Click \"Save\"", "DONE"]
            .iter()
            .find_map(|prefix| {
                options
                    .iter()
                    .position(|(_, label)| label.starts_with(prefix))
            })
            .unwrap()
    })
}

fn selected(adapter: &Adapter) -> Vec<String> {
    adapter
        .decisions
        .lock()
        .unwrap()
        .iter()
        .map(|d| d["selected"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn find_keeps_each_field_and_submission_a_separate_decision() {
    let (page, mut task) = fields(2, "");
    task["find"] = json!("Pending");
    let adapter = prefer_batch();
    let mut client = client(&adapter, "mixed");
    let result = run(&mut client, task, &[]);
    assert_verified(&mut client, &result);
    let calls = adapter.decisions.lock().unwrap();
    assert_eq!(calls.len(), 3);
    assert!(calls[0]["request"]["state"]["page"].get("find").is_none());
    for call in &calls[1..] {
        let shown = &call["request"]["state"]["page"]["find"];
        assert_eq!(shown["scope"], "loaded_document");
        assert_eq!(shown["matches"][0]["text"], "Pending");
    }
    assert!(calls[2]["selected"].as_str().unwrap().contains("Save"));
    assert_eq!(
        *page.events.lock().unwrap(),
        [json!(["/save", "f0=privateMarker0&f1=privateMarker1"])]
    );
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn fields_preserve_steps_and_require_an_explicit_submit() {
    for (mode, n, calls) in [
        ("off", 2, 3),
        ("strict", 5, 6),
        ("fields", 5, 2),
        ("mixed", 6, 3),
    ] {
        let (page, task) = fields(n, "");
        let adapter = prefer_batch();
        let mut client = client(&adapter, mode);
        let result = run(&mut client, task, &[]);
        assert_verified(&mut client, &result);
        let decisions = selected(&adapter);
        assert_eq!(decisions.len(), calls, "{mode}: {decisions:?}");
        assert_eq!(result.result["usage"]["calls"], calls);
        assert_eq!(result.result["usage"]["steps"], n + 1);
        let last = decisions.last().unwrap();
        assert!(
            last.contains("Save") && (last.starts_with("Submit ") || last.starts_with("Click ")),
            "{decisions:?}"
        );
        if calls < n + 1 {
            assert!(decisions[0].starts_with("Batch "), "{decisions:?}");
            for i in 0..5 {
                assert!(
                    decisions[0].contains(&format!("Field {i}")),
                    "{decisions:?}"
                );
            }
            assert!(!decisions[0].contains("Field 5"));
        }
        assert!(!decisions.join(" ").contains("privateMarker"));
        assert!(!result.result.to_string().contains("privateMarker"));
        let expected = (0..n)
            .map(|i| format!("f{i}=privateMarker{i}"))
            .collect::<Vec<_>>()
            .join("&");
        assert_eq!(*page.events.lock().unwrap(), [json!(["/save", expected])]);
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn done_does_not_submit_a_ready_profile() {
    for mode in ["strict", "fields", "mixed"] {
        let fixture = matrix_fixtures::start("profile_form").unwrap();
        let adapter = Adapter::priorities(vec![
            "Fill \"Full name\"",
            "Fill \"Email\"",
            "Select \"Express\"",
        ]);
        let mut task = request(&fixture);
        task["limits"]["max_provider_calls"] = json!(if mode == "strict" { 4 } else { 6 });
        let result = run(&mut client(&adapter, mode), task, &[]).result;
        let decisions = selected(&adapter);
        assert_eq!(
            result["usage"]["steps"], 3,
            "{mode}: {result} {decisions:?}"
        );
        assert!(decisions.len() >= 4);
        assert!(decisions[3..].iter().all(|s| s.starts_with("DONE")));
        assert_ne!(result["terminal"], "verified");
        assert_eq!(fixture.oracle().unwrap()["observed"], json!([]));
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn explicit_enter_and_click_bind_the_form_until_submission() {
    for (prefix, script, allow) in [
        ("Press Enter", "", true),
        (
            "Press Enter",
            "document.querySelector('input').onfocus=()=>document.querySelector('#save').formAction='/changed'",
            false,
        ),
        (
            "Click",
            "document.querySelector('#save').onclick=()=>document.querySelector('#hiddenState').value='changed'",
            false,
        ),
    ] {
        let page = form(
            r#"<label>Name <input name="who" value="test"></label><input type="hidden" id="hiddenState" name="extra" value="original">"#,
            script,
        );
        let adapter = Adapter::priorities(vec![prefix, "Submit "]);
        let task = page.request("Save the form", json!({}));
        let result = run(&mut client(&adapter, "strict"), task, &[]).result;
        let choices = selected(&adapter);
        assert!(
            choices[0].starts_with(prefix)
                || (prefix == "Click" && choices[0].starts_with("Submit ")),
            "{choices:?}"
        );
        if allow {
            assert_eq!(result["terminal"], "verified", "{result}");
            assert_eq!(
                *page.events.lock().unwrap(),
                [json!(["/save", "who=test&extra=original"])]
            );
        } else {
            assert_ne!(result["terminal"], "verified", "{result}");
            assert!(page.events.lock().unwrap().is_empty(), "{result}");
        }
    }
}

const HIDDEN_SELECT: &str = r#"<select hidden name="tier" id="tier"><optgroup id="tiers" label="Levels"><option value="standard" selected>Standard</option><option value="other">Other</option></optgroup></select>"#;

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn strict_submission_binds_hidden_options_and_direction_fields() {
    for (attributes, mutation, expected) in [
        (
            "dirname='direction'",
            "",
            Some("who=test&direction=ltr&tier=standard"),
        ),
        ("", "tiers.disabled=true", None),
        (
            "",
            "tier.options[0].replaceWith(tier.options[0].cloneNode(true))",
            None,
        ),
        ("", "tier.options[0].label='Changed'", None),
        ("", "tier.prepend(tier.options[0])", None),
        ("", "who.setAttribute('dirname','direction')", None),
        (
            "dirname='direction'",
            "document.documentElement.dir='rtl'",
            None,
        ),
    ] {
        let page = form(
            &format!(
                r#"<label>Name <input id="who" name="who" value="test" {attributes}></label>{HIDDEN_SELECT}"#
            ),
            &format!("save.onclick=()=>{{ {mutation}; }}"),
        );
        let task = page.request("Save the form", json!({}));
        let adapter = Adapter::priorities(vec!["Submit ", "Click ", "UNABLE"]);
        let result = run(&mut client(&adapter, "strict"), task, &[]).result;
        let decisions = selected(&adapter);
        assert!(decisions[0].contains("Save"), "{decisions:?}");
        assert_eq!(result["usage"]["steps"], 1, "{mutation}: {result}");
        if let Some(body) = expected {
            assert_eq!(result["terminal"], "verified", "{result}");
            assert_eq!(*page.events.lock().unwrap(), [json!(["/save", body])]);
        } else {
            assert_ne!(result["terminal"], "verified", "{mutation}: {result}");
            assert!(
                page.events.lock().unwrap().is_empty(),
                "{mutation}: {result}"
            );
        }
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn hidden_optgroup_change_stops_before_the_next_batch_input() {
    let (page, task) = fields(
        2,
        &format!(
            r#"save.insertAdjacentHTML('beforebegin', '{HIDDEN_SELECT}');
        f0.oninput=()=>tiers.disabled=true;
        f1.oninput=()=>fetch('/unexpected');"#,
        ),
    );
    let adapter = prefer_batch();
    let result = run(&mut client(&adapter, "fields"), task, &[]).result;
    assert!(selected(&adapter)[0].starts_with("Batch "), "{result}");
    assert_eq!(result["usage"]["steps"], 1, "{result}");
    assert_eq!(result["usage"]["calls"], 1, "{result}");
    assert!(
        evidence_records(&result)
            .iter()
            .any(|e| e == "batch_stop:reason=postcondition_failed"),
        "{result}"
    );
    assert!(page.events.lock().unwrap().is_empty());
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn checks_stop_the_remaining_fields_even_without_a_new_decision() {
    let (page, mut task) = fields(3, "f1.oninput=()=>fetch('/unexpected')");
    task["checks"] = json!([{"kind":"value","target":"#f0","expected":"privateMarker0"}]);
    let adapter = prefer_batch();
    let mut client = client(&adapter, "fields");
    let result = run(&mut client, task, &[]);
    assert_verified(&mut client, &result);
    assert!(selected(&adapter)[0].starts_with("Batch "));
    assert_eq!(result.result["usage"]["calls"], 1);
    assert_eq!(result.result["usage"]["steps"], 1);
    let evidence = evidence_records(&result.result);
    assert!(
        evidence
            .iter()
            .any(|e| e == "batch_stop:reason=checks_passed")
    );
    assert!(
        evidence
            .iter()
            .any(|e| { e == "batches:offered=1 selected=1 planned=3 confirmed=1 stopped=1" })
    );
    assert!(page.events.lock().unwrap().is_empty());
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn changed_field_or_replaced_sibling_stops_before_a_second_input() {
    for mutation in [
        "f0.value='corrected'",
        "f1.replaceWith(f1.cloneNode())",
        "f1.value='auto'",
    ] {
        let (page, mut task) = fields(2, &format!(
            "f0.oninput=()=>{{ {mutation}; document.querySelector('#status').textContent='Complete'; }};
            document.addEventListener('input',e=>{{if(e.target.id==='f1') fetch('/unexpected')}});"
        ));
        task["limits"]["max_provider_calls"] = json!(3);
        let adapter = prefer_batch();
        let result = run(&mut client(&adapter, "fields"), task, &[]).result;
        assert!(selected(&adapter)[0].starts_with("Batch "), "{result}");
        assert_ne!(result["terminal"], "verified", "{mutation}: {result}");
        assert_eq!(result["usage"]["steps"], 1, "{mutation}: {result}");
        assert_eq!(result["usage"]["calls"], 1, "{mutation}: {result}");
        assert!(
            evidence_records(&result)
                .iter()
                .any(|e| e == "batch_stop:reason=postcondition_failed")
        );
        assert!(page.events.lock().unwrap().is_empty());
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn an_observed_request_stops_the_batch_before_reporting_success() {
    for confirmed in [false, true] {
        for method in ["POST", "GET"] {
            let (page, mut task) = fields(2, &format!(
                "f0.oninput=()=>{{fetch('/effect',{{method:'{method}'}});document.querySelector('#status').textContent='Complete';}};
                 f1.oninput=()=>fetch('/unexpected');"
            ));
            if confirmed {
                task["require_confirmation"] = json!(true);
            }
            let adapter = prefer_batch();
            let result = run_answering(&mut client(&adapter, "fields"), task, |scope, index| {
                assert!(confirmed && index == 0);
                assert_eq!(scope["kind"], "alpha");
                json!({"action":"accept","content":{"reviewed":true}})
            });
            assert_eq!(result.forms.len(), usize::from(confirmed));
            assert!(
                selected(&adapter)[0].starts_with("Batch "),
                "{}",
                result.result
            );
            assert_eq!(
                result.result["terminal"], "outcome_unknown",
                "{}",
                result.result
            );
            assert_eq!(result.result["reason"], "action_outcome_unknown");
            assert_eq!(result.result["usage"]["calls"], 1);
            assert_eq!(*page.events.lock().unwrap(), [json!(["/effect", ""])]);
        }
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn native_change_post_stops_the_batch_before_the_next_input() {
    let (page, task) = fields(
        2,
        r#"
        f0.onchange=e=>{
            if (e.isTrusted) fetch('/change', {method:'POST', body:f0.value});
        };
        f1.oninput=()=>fetch('/unexpected', {method:'POST', body:f1.value});"#,
    );
    let adapter = prefer_batch();
    let result = run(&mut client(&adapter, "fields"), task, &[]).result;
    let decisions = selected(&adapter);
    assert_eq!(decisions.len(), 1, "{decisions:?} {result}");
    assert!(decisions[0].starts_with("Batch "), "{decisions:?}");
    assert_eq!(
        *page.events.lock().unwrap(),
        [json!(["/change", "privateMarker0"])],
        "{result}"
    );
    assert_eq!(result["terminal"], "outcome_unknown", "{result}");
    assert_eq!(result["reason"], "action_outcome_unknown");
    assert_eq!(result["usage"]["calls"], 1);
    assert_eq!(result["recovery"]["action_ordinal"], 2, "{result}");
    assert_eq!(result["usage"]["steps"], 2, "{result}");
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn unsupported_contexts_and_insufficient_budgets_keep_single_choices() {
    for restriction in ["calls", "steps", "privacy", "checks"] {
        let (page, mut task) = fields(2, "");
        match restriction {
            "calls" => task["limits"]["max_provider_calls"] = json!(1),
            "steps" => task["limits"]["max_steps"] = json!(2),
            "privacy" => task["privacy"]["blocked_literals"] = json!(["Batch "]),
            _ => task["checks"] = json!([]),
        }
        let adapter = Adapter::priorities(vec!["Fill "]);
        let result = run(&mut client(&adapter, "fields"), task, &[]).result;
        let decisions = adapter.decisions.lock().unwrap();
        assert!(!decisions.is_empty(), "{restriction}: {result}");
        for decision in decisions.iter() {
            assert!(
                !decision["request"]["questions"]["action"]["criteria"]
                    .to_string()
                    .contains("Batch "),
                "{restriction}: {decision}"
            );
        }
        assert!(
            decisions[0]["selected"]
                .as_str()
                .unwrap()
                .starts_with("Fill ")
        );
        assert_eq!(result["usage"]["steps"], 1);
        if restriction == "calls" {
            assert_eq!(result["reason"], "budget_limit");
        }
        assert!(page.events.lock().unwrap().is_empty());
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn mixed_filters_skip_matching_settings_and_stop_on_changed_options() {
    for mutate in [false, true] {
        let script = if mutate {
            "stock.onchange=()=>delivery.add(new Option('Late', 'late')); delivery.onchange=()=>fetch('/unexpected')"
        } else {
            ""
        };
        let page = form(
            r#"<label>In stock<input type="checkbox" id="stock"></label>
            <label>Delivery<select id="delivery"><option value="normal">Standard</option><option value="express">Express</option></select></label>
            <label>Local<input type="checkbox" id="local" checked></label>"#,
            script,
        );
        let mut task = page.request(
            "Set filters: In stock=on, Delivery=Express, Local=on",
            json!({}),
        );
        task["checks"] = json!([
            {"kind":"count","target":"#stock","expected":1},
            {"kind":"count","target":"#stock:checked","expected":1},
            {"kind":"value","target":"#delivery","expected":"express"},
            {"kind":"count","target":"#local:checked","expected":1}
        ]);
        let adapter = prefer_batch();
        let mut client = client(&adapter, "mixed");
        let result = run(&mut client, task, &[]);
        let decisions = selected(&adapter);
        assert_eq!(decisions.len(), 1, "{decisions:?} {}", result.result);
        assert!(
            decisions[0].starts_with("Batch ")
                && decisions[0].contains("In stock")
                && decisions[0].contains("Express")
                && !decisions[0].contains("Local"),
            "{decisions:?}"
        );
        if mutate {
            assert_ne!(result.result["terminal"], "verified");
            assert_eq!(result.result["usage"]["steps"], 1);
        } else {
            assert_verified(&mut client, &result);
            assert_eq!(result.result["usage"]["steps"], 2);
        }
        assert!(page.events.lock().unwrap().is_empty());
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn mixed_filters_preflight_the_last_edit_before_any_input() {
    for (last, constraint, goal, ordinary, valid) in [
        (
            r#"<input type="checkbox" id="local" checked>"#,
            "local.required=true",
            "off",
            "Uncheck",
            false,
        ),
        (
            r#"<input type="checkbox" id="local" checked>"#,
            "",
            "off",
            "Uncheck",
            true,
        ),
        (
            r#"<select id="local" required><option value="">Pick</option><option value="express">Express</option></select>"#,
            "local.setCustomValidity('blocked')",
            "Express",
            "Select",
            false,
        ),
        (
            r#"<select id="local" required><option value="">Pick</option><option value="express">Express</option></select>"#,
            "",
            "Express",
            "Select",
            true,
        ),
    ] {
        let script = if valid {
            String::new()
        } else {
            format!("{constraint}; document.oninput=()=>fetch('/unexpected')")
        };
        let page = form(
            &format!(
                r#"<label>In stock<input type="checkbox" required id="stock"></label><label>Local{last}</label>"#
            ),
            &script,
        );
        let mut task = page.request(
            &format!("Set filters: In stock=on, Local={goal}"),
            json!({}),
        );
        let last_check = if goal == "off" {
            json!({"kind":"count","target":"#local:not(:checked)","expected":1})
        } else {
            json!({"kind":"value","target":"#local","expected":"express"})
        };
        task["checks"] =
            json!([{"kind":"count","target":"#stock:checked","expected":1},last_check]);
        let adapter = Adapter::priorities(vec!["Batch ", "UNABLE"]);
        let mut client = client(&adapter, "mixed");
        let result = run(&mut client, task, &[]);
        let decisions = adapter.decisions.lock().unwrap();
        assert!(!decisions.is_empty(), "{}", result.result);
        let labels = decisions[0]["request"]["questions"]["action"]["criteria"]
            .as_object()
            .unwrap();
        for prefix in ["Check ", ordinary] {
            assert!(
                labels
                    .values()
                    .any(|v| v.as_str().unwrap().starts_with(prefix)),
                "{labels:?}"
            );
        }
        assert_eq!(
            labels
                .values()
                .any(|v| v.as_str().unwrap().starts_with("Batch ")),
            valid,
            "{constraint}: {labels:?}"
        );
        if valid {
            assert_eq!(decisions.len(), 1);
            assert_verified(&mut client, &result);
            assert_eq!(result.result["usage"]["steps"], 2);
        } else {
            assert_eq!(result.result["usage"]["steps"], 0, "{}", result.result);
        }
        assert!(page.events.lock().unwrap().is_empty());
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn truncated_text_on_focus_prevents_insertion_and_replay() {
    let (page, task) = fields(
        2,
        r#"
        f0.onfocus=()=>document.body.append('x'.repeat(262145));
        document.onkeydown=document.oninput=()=>fetch('/unexpected');"#,
    );
    let adapter = prefer_batch();
    let result = run(&mut client(&adapter, "fields"), task, &[]).result;
    assert!(selected(&adapter)[0].starts_with("Batch "), "{result}");
    assert_eq!(result["reason"], "action_outcome_unknown", "{result}");
    assert_eq!(result["recovery"]["proof"]["input_phase"], "before_focus");
    assert_eq!(result["usage"]["steps"], 1);
    assert_eq!(result["usage"]["calls"], 1);
    assert!(page.events.lock().unwrap().is_empty());
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn only_a_fresh_model_choice_can_submit_after_done() {
    let fixture = matrix_fixtures::start("profile_form").unwrap();
    let adapter = Adapter::priorities(vec![
        "Fill \"Full name\"",
        "Fill \"Email\"",
        "Select \"Express\"",
        "DONE",
        "Submit \"Confirm profile\"",
    ]);
    let mut task = request(&fixture);
    task["limits"]["max_provider_calls"] = json!(6);
    let mut client = client(&adapter, "strict");
    let result = run(&mut client, task, &[]);
    assert_verified(&mut client, &result);
    let decisions = selected(&adapter);
    assert_eq!(decisions.len(), 5, "{decisions:?}");
    assert!(decisions[3].starts_with("DONE"));
    assert!(decisions[4].starts_with("Submit \"Confirm profile\""));
    assert_eq!(result.result["usage"]["steps"], 4);
    assert_eq!(result.result["usage"]["calls"], 5);
    let oracle = fixture.oracle().unwrap();
    assert_eq!(oracle["observed"], oracle["expected"]);
    assert_eq!(oracle["observed"].as_array().unwrap().len(), 1);
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn a_changed_target_on_focus_after_the_first_field_cannot_accept_input() {
    let (page, task) = fields(
        3,
        r#"
        f1.onfocus=()=>f1.value='prefilled';
        document.addEventListener('input',e=>{if(e.target.id!=='f0') fetch('/unexpected')});"#,
    );
    let adapter = prefer_batch();
    let result = run(&mut client(&adapter, "fields"), task, &[]).result;
    assert!(selected(&adapter)[0].starts_with("Batch "), "{result}");
    // Focusing a control can itself dispatch a page-defined effect.
    assert_eq!(result["reason"], "action_outcome_unknown", "{result}");
    assert_eq!(result["recovery"]["action_ordinal"], 2);
    assert_eq!(result["recovery"]["proof"]["input_phase"], "before_focus");
    assert_eq!(result["usage"]["steps"], 2, "{result}");
    assert_eq!(result["usage"]["calls"], 1, "{result}");
    assert!(page.events.lock().unwrap().is_empty());
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn a_batch_grants_no_right_to_click_an_opaque_control() {
    let page = form(
        r#"<label>First<input name="first" required></label>
        <label>Last<input name="last" required></label>
        <button type="button" onclick="fetch('/unexpected')">Preview</button>"#,
        "",
    );
    let adapter = Adapter::priorities(vec!["Batch ", "Click \"Preview\""]);
    let task = page.request(
        "Fill in the fields and preview",
        json!({"First":"Alice","Last":"Smith"}),
    );
    let run = run_answering(&mut client(&adapter, "fields"), task, |scope, index| {
        assert_eq!(index, 0);
        assert_eq!(scope["operation"], "click");
        assert!(scope["description"].as_str().unwrap().contains("Preview"));
        json!({"action":"decline"})
    });
    assert_eq!(run.forms.len(), 1, "{}", run.result);
    assert!(selected(&adapter)[0].starts_with("Batch "));
    assert_eq!(run.result["reason"], "admission_declined");
    assert_eq!(run.result["usage"]["calls"], 2);
    assert_eq!(run.result["usage"]["steps"], 2);
    assert!(page.events.lock().unwrap().is_empty());
}

#[test]
fn invalid_process_mode_fails_before_startup() {
    let output = Command::new(env!("CARGO_BIN_EXE_decision-browser"))
        .args(["serve", "--admission", "task_scope"])
        .env_clear()
        .env("DECISION_BROWSER_ACTION_BATCHES", "mixed-with-submit")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn choosing_an_individual_field_does_not_activate_an_offered_group() {
    let (page, task) = fields(2, "f1.oninput=()=>fetch('/unexpected')");
    let adapter = Adapter::priorities(vec!["Fill \"Field 0\""]);
    let result = run(&mut client(&adapter, "fields"), task, &[]).result;
    let decisions = adapter.decisions.lock().unwrap();
    assert!(
        decisions[0]["request"]["questions"]["action"]["criteria"]
            .as_object()
            .unwrap()
            .values()
            .any(|label| label.as_str().unwrap().starts_with("Batch "))
    );
    assert!(
        decisions[0]["selected"]
            .as_str()
            .unwrap()
            .starts_with("Fill \"Field 0\"")
    );
    assert_eq!(result["usage"]["steps"], 1, "{result}");
    assert!(page.events.lock().unwrap().is_empty());
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn stale_group_during_provider_call_reproposes_without_admission_or_input() {
    for (kind, mutation) in [
        ("dom", "f1.replaceWith(f1.cloneNode());"),
        ("text", "document.body.append('x'.repeat(262145));"),
        ("select", "delivery.setCustomValidity('blocked');"),
        ("network", "fetch('/background');"),
    ] {
        let (page, task, mode) = if kind == "select" {
            // The placeholder already makes the select invalid. Checking its
            // current validity bit alone cannot see the new persistent error.
            let page = form(
                r#"<label>In stock<input type="checkbox" id="stock"></label>
                <label>Delivery<select id="delivery" required><option value="">Pick</option><option value="express">Express</option></select></label>"#,
                "document.oninput=()=>fetch('/unexpected')",
            );
            let task = page.request("Set filters: In stock=on, Delivery=Express", json!({}));
            (page, task, "mixed")
        } else {
            let (page, task) = fields(2, "f0.onfocus=()=>fetch('/unexpected')");
            (page, task, "fields")
        };
        let temporary = std::env::temp_dir().join(format!(
            "batch-provider-change-{kind}-{}",
            std::process::id()
        ));
        std::fs::create_dir(&temporary).unwrap();
        let profile = temporary.clone();
        let url = task["start_url"].as_str().unwrap().to_owned();
        let mut first = true;
        let adapter = Adapter::new(move |options| {
            let prefix = if std::mem::take(&mut first) {
                evaluate_owned_chrome(
                    &profile,
                    &url,
                    &format!("(() => {{ {mutation} return true; }})()"),
                );
                "Batch "
            } else {
                assert!(!options.iter().any(|(_, label)| label.starts_with("Batch ")));
                "UNABLE"
            };
            options
                .iter()
                .position(|(_, label)| label.starts_with(prefix))
                .unwrap()
        });
        let mut client = adapter.configured_client(Some(&temporary), None, Some(mode));
        let result = run(&mut client, task, &[]).result;
        drop(client);
        std::fs::remove_dir_all(temporary).unwrap();
        assert_eq!(result["usage"]["steps"], 0, "{kind}: {result}");
        assert_eq!(result["usage"]["calls"], 2, "{kind}: {result}");
        assert!(result["recovery"].is_null(), "{kind}: {result}");
        assert_eq!(
            evidence_records(&result)
                .iter()
                .filter(|record| *record == "recovery:observe_and_repropose")
                .count(),
            1,
            "{kind}: {result}"
        );
        let expected = if kind == "network" {
            vec![json!(["/background", ""])]
        } else {
            vec![]
        };
        assert_eq!(*page.events.lock().unwrap(), expected);
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn invalid_last_field_never_offers_a_group_or_edits_the_prefix() {
    for constraint in [
        "f1.maxLength=13",
        "f1.pattern='[0-9]+'",
        "f1.type='email'",
        "f1.type='url'",
    ] {
        let (page, task) = fields(
            2,
            &format!("{constraint}; document.oninput=()=>fetch('/unexpected')"),
        );
        let adapter = Adapter::priorities(vec![]);
        let result = run(&mut client(&adapter, "fields"), task, &[]).result;
        let decisions = adapter.decisions.lock().unwrap();
        assert!(!decisions.is_empty(), "{constraint}: {result}");
        for decision in decisions.iter() {
            let labels = decision["request"]["questions"]["action"]["criteria"]
                .as_object()
                .unwrap();
            for field in ["Field 0", "Field 1"] {
                assert!(
                    labels
                        .values()
                        .any(|v| v.as_str().unwrap().starts_with(&format!("Fill {field:?}"))),
                    "{constraint}: {labels:?}"
                );
            }
            assert!(
                labels
                    .values()
                    .all(|v| !v.as_str().unwrap().starts_with("Batch ")
                        && !v.as_str().unwrap().contains("privateMarker"))
            );
        }
        assert_eq!(result["usage"]["steps"], 0, "{constraint}: {result}");
        assert!(page.events.lock().unwrap().is_empty());
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn strict_menu_omits_unbound_submit_and_its_prepare_alias() {
    for mode in ["off", "strict", "fields", "mixed"] {
        let (page, task) = fields(2, "save.form.append(document.createElement('fieldset'))");
        let adapter = Adapter::priorities(vec!["Fill \"Field 0\"", "Fill \"Field 1\"", "UNABLE"]);
        let result = run(&mut client(&adapter, mode), task, &[]).result;
        let decisions = adapter.decisions.lock().unwrap();
        assert!(decisions.len() >= 3, "{mode}: {result}");
        for (index, decision) in decisions.iter().enumerate() {
            let labels = decision["request"]["questions"]["action"]["criteria"]
                .as_object()
                .unwrap();
            assert_eq!(
                labels.values().any(|v| {
                    let s = v.as_str().unwrap();
                    s.starts_with("Prepare ")
                        || s.starts_with("Submit ")
                        || s.starts_with("Click \"Save\"")
                }),
                mode == "off",
                "{mode} decision {index}: {labels:?}"
            );
        }
        assert_eq!(result["usage"]["steps"], 2, "{mode}: {result}");
        assert!(page.events.lock().unwrap().is_empty());
    }
}
