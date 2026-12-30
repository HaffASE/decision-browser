//! Inspect WAIT and scroll choices sent to the local provider after real wheel input.
use super::*;

fn label<'a>(call: &'a Value, prefix: &str) -> &'a str {
    call["request"]["questions"]["action"]["criteria"]
        .as_object()
        .unwrap()
        .values()
        .filter_map(Value::as_str)
        .find(|label| label.starts_with(prefix))
        .unwrap()
}

fn assert_ordinary(call: &Value) {
    assert_eq!(label(call, "Wait"), "Wait for a changing page");
    assert_eq!(label(call, "Scroll down"), "Scroll down");
}

fn choose(options: &[(String, String)], prefix: &str) -> usize {
    options
        .iter()
        .position(|(_, label)| label.starts_with(prefix))
        .unwrap_or_else(|| panic!("{prefix}: {options:?}"))
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn delayed_results_keep_wait_ordinary_until_loading_finishes() {
    let page = Page::new(
        r#"<!doctype html><body style="height:400vh">
        <section style="position:fixed;top:1em" aria-busy="false">
            <p id="status">Pending</p>
        </section>
        <script>
        addEventListener('scroll', async () => {
            const section = document.querySelector('section');
            section.setAttribute('aria-busy', 'true');
            await new Promise(resolve => window.finishLoading = resolve);
            section.setAttribute('aria-busy', 'false');
            document.querySelector('#status').textContent = 'Complete';
        }, {once:true});
        </script>"#,
    );
    let temporary = std::env::temp_dir().join(format!("scroll-loading-{}", std::process::id()));
    std::fs::create_dir(&temporary).unwrap();
    let profile = temporary.clone();
    let url = format!("{}/", page.server.url);
    let mut call = 0;
    let adapter = Adapter::new(move |options| {
        call += 1;
        if call == 4 {
            // Release the page's pending operation during the third wait,
            // independent of Chrome startup and the earlier decision timings.
            evaluate_owned_chrome(
                &profile,
                &url,
                "document.querySelector('section').ariaBusy === 'true' && typeof window.finishLoading === 'function' && !!setTimeout(window.finishLoading, 120)",
            );
        }
        choose(options, if call == 1 { "Scroll down" } else { "Wait" })
    });
    let mut client = adapter.client_with_tmpdir(Some(&temporary));
    let observed = run(
        &mut client,
        page.request(
            "Scroll to load the results and wait for completion.",
            json!({}),
        ),
        &[],
    );
    assert_verified(&mut client, &observed);
    drop(client);
    std::fs::remove_dir_all(temporary).unwrap();
    let calls = adapter.decisions.lock().unwrap();
    assert_eq!(calls.len(), 4);
    for call in &calls[1..] {
        assert_ordinary(call);
        assert_eq!(call["selected"], "Wait for a changing page");
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn infinite_scroll_appends_content_and_flags_a_repeated_wait_scroll_cycle() {
    let page = Page::new(
        r#"<!doctype html><body style="margin:0">
        <aside style="position:fixed;top:1em">
            <p id="status">Batch 1</p>
            <label hidden><input type="checkbox">Choose batch three</label>
        </aside>
        <main><article style="height:calc(100vh + 600px)">First results</article></main>
        <script>
        const feed = document.querySelector('main');
        const result = document.querySelector('#status');
        addEventListener('scroll', () => {
            // A single wheel gesture can generate many scroll events.
            if (scrollY < (feed.childElementCount - 1) * 500 + 100) return;
            const next = document.createElement('article');
            next.style.height = '100vh';
            feed.append(next);
            next.textContent = 'Results ' + feed.childElementCount;
            result.textContent = 'Batch ' + feed.childElementCount;
            if (feed.childElementCount === 3) document.querySelector('label').hidden = false;
        });
        document.querySelector('input').onchange = () => result.textContent = 'Complete';
        </script>"#,
    );
    let mut script = [
        "Wait",
        "Wait",
        "Scroll down",
        "Wait",
        "Wait",
        "Scroll down",
        r#"Check "Choose batch three""#,
    ]
    .into_iter();
    let adapter = Adapter::new(move |options| choose(options, script.next().unwrap()));
    let mut client = adapter.client();
    let observed = run(
        &mut client,
        page.request("Find and choose batch three.", json!({})),
        &[],
    );
    assert_verified(&mut client, &observed);
    let calls = adapter.decisions.lock().unwrap();
    assert_eq!(calls.len(), 7);
    for i in [2, 5] {
        assert!(label(&calls[i], "Wait").contains("unchanged"));
        assert_eq!(calls[i]["selected"], label(&calls[i], "Scroll down"));
    }
    for (index, batch) in [(3, "Batch 2"), (6, "Batch 3")] {
        let call = &calls[index];
        let text = call["request"]["state"]["page"]["page"]["text"]
            .as_str()
            .unwrap();
        assert!(text.contains(batch), "{text}");
        assert_eq!(label(call, "Wait"), "Wait for a changing page");
        let scroll = label(call, "Scroll down");
        assert!(scroll.contains("continue"), "{scroll}");
        assert_eq!(scroll.contains("cycle"), index == 6, "{scroll}");
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn virtual_table_replaces_old_find_matches_on_scroll() {
    let page = Page::new(
        r#"<!doctype html><body style="height:400vh">
        <aside style="position:fixed;top:1em">
            <p id="status">Choose a route</p>
            <label><input type="checkbox" value="North">North</label>
            <label><input type="checkbox" value="South">South</label>
        </aside>
        <table style="position:absolute;top:250vh"><tbody><tr><td>Route North</td></tr></tbody></table>
        <script>
        // A virtualizer can recycle rows without moving the document.
        addEventListener('wheel', event => {
            event.preventDefault();
            document.querySelector('tbody').innerHTML = '<tr><td>Route South</td></tr>';
        }, {once:true, passive:false});
        document.addEventListener('change', event => {
            document.querySelector('#status').textContent =
                event.target.value === 'South' ? 'Complete' : 'Wrong route';
        });
        </script>"#,
    );
    let mut call = 0;
    let adapter = Adapter::with_request(move |request, options| {
        call += 1;
        let prefix = match call {
            1 => "Wait",
            2 => "Scroll down",
            3 if request["state"]["page"]["find"]["matches"]
                .to_string()
                .contains("Route South") =>
            {
                r#"Check "South""#
            }
            _ => r#"Check "North""#,
        };
        choose(options, prefix)
    });
    let mut client = adapter.client();
    let mut request = page.request("Choose the route in the next group of rows.", json!({}));
    request["find"] = json!("route");
    let observed = run(&mut client, request, &[]);
    assert_verified(&mut client, &observed);
    let calls = adapter.decisions.lock().unwrap();
    assert_eq!(calls.len(), 3);
    for (index, current, stale) in [
        (1, "Route North", "Route South"),
        (2, "Route South", "Route North"),
    ] {
        let state = &calls[index]["request"]["state"]["page"];
        let hits = state["find"]["matches"].to_string();
        assert!(hits.contains(current) && !hits.contains(stale), "{hits}");
        assert!(!state["page"]["text"].as_str().unwrap().contains(current));
    }
    assert_ordinary(&calls[2]);
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn pending_fetch_without_a_busy_indicator_keeps_wait_available() {
    for trigger in [1, 2, 3] {
        pending_fetch_after_scroll(trigger);
    }
}

fn pending_fetch_after_scroll(trigger: usize) {
    let (release, ready) = std::sync::mpsc::channel();
    let server = Loopback::serve(move |path, _| {
        if path == "/results" {
            ready.recv_timeout(Duration::from_secs(12)).unwrap();
            return ("text/plain".into(), "Complete".into());
        }
        (
            "text/html".into(),
            r#"<!doctype html><link rel="icon" href="data:,">
            <body style="height:400vh"><p style="position:fixed" id="status">Pending</p>
            <script>
            let started = false;
            addEventListener('scroll', async () => {
                if (started || scrollY < TRIGGER) return;
                started = true;
                const response = await fetch('/results');
                document.querySelector('#status').textContent = await response.text();
            });
            </script>"#
                .replace("TRIGGER", &(trigger * 500 - 250).to_string()),
        )
    });
    let page = Page {
        server,
        events: Default::default(),
    };
    // The third scroll follows an idle WAIT after two advancing scrolls.
    // It starts a request just as the restriction would otherwise be active.
    let scroll_calls: &[usize] = match trigger {
        1 => &[3],
        2 => &[3, 4],
        3 => &[3, 4, 6],
        _ => unreachable!(),
    };
    let start = *scroll_calls.last().unwrap();
    let mut call = 0;
    let adapter = Adapter::new(move |options| {
        call += 1;
        if trigger == 3 && call == start {
            assert!(!options.iter().any(|(_, label)| label.starts_with("Wait")));
        }
        if call == start + 3 {
            release.send(()).unwrap();
        }
        choose(
            options,
            if scroll_calls.contains(&call) {
                "Scroll down"
            } else {
                "Wait"
            },
        )
    });
    let mut client = adapter.client();
    let observed = run(
        &mut client,
        page.request("Scroll and wait for the results.", json!({})),
        &[],
    );
    assert_verified(&mut client, &observed);
    let calls = adapter.decisions.lock().unwrap();
    assert!(calls.len() >= start + 3);
    assert!(label(&calls[2], "Wait").contains("unchanged"));
    assert_eq!(calls[2]["selected"], "Scroll down");
    if trigger == 2 {
        assert!(label(&calls[3], "Scroll down").contains("continue now"));
    }
    // The triggering scroll started a real request. Suppress continuation
    // even while the visible page is still byte-for-byte unchanged.
    for call in &calls[start..start + 3] {
        assert_ordinary(call);
        assert_eq!(call["selected"], "Wait for a changing page");
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn delayed_xhr_restarts_the_unchanged_wait_streak_after_results_arrive() {
    let (release, ready) = std::sync::mpsc::channel();
    let server = Loopback::serve(move |path, _| {
        if path == "/results" {
            ready.recv_timeout(Duration::from_secs(12)).unwrap();
            return ("text/plain".into(), "Results ready".into());
        }
        (
            "text/html".into(),
            r#"<!doctype html><link rel="icon" href="data:,">
            <body style="height:400vh"><aside style="position:fixed">
                <p id="status">Pending</p>
                <label hidden><input type="checkbox">Confirm results</label>
            </aside>
            <script>
            const statusText = document.querySelector('#status');
            addEventListener('scroll', () => {
                const xhr = new XMLHttpRequest();
                xhr.open('GET', '/results');
                xhr.onload = () => {
                    statusText.textContent = xhr.responseText;
                    document.querySelector('label').hidden = false;
                };
                xhr.send();
            }, {once:true});
            document.querySelector('input').onchange = () => statusText.textContent = 'Complete';
            </script>"#
                .into(),
        )
    });
    let page = Page {
        server,
        events: Default::default(),
    };
    let mut call = 0;
    let mut loaded = 0;
    let adapter = Adapter::with_request(move |request, options| {
        call += 1;
        if call == 4 {
            // Hold the actual XHR through two unchanged WAITs. Count fresh
            // observations from the rendered response, independent of timing.
            release.send(()).unwrap();
        }
        if request["state"]["page"]["page"]["text"]
            .as_str()
            .unwrap()
            .contains("Results ready")
        {
            loaded += 1;
        }
        choose(
            options,
            if call == 1 {
                "Scroll down"
            } else if loaded == 3 {
                r#"Check "Confirm results""#
            } else {
                "Wait"
            },
        )
    });
    let mut client = adapter.client();
    let observed = run(
        &mut client,
        page.request("Scroll, wait for results, then confirm them.", json!({})),
        &[],
    );
    assert_verified(&mut client, &observed);
    let calls = adapter.decisions.lock().unwrap();
    assert!(calls.len() >= 7);
    for call in &calls[1..calls.len() - 1] {
        assert_ordinary(call);
        assert_eq!(call["selected"], "Wait for a changing page");
    }
    let last = calls.last().unwrap();
    assert!(label(last, "Wait").contains("Two waits left the observation unchanged"));
    assert_eq!(label(last, "Scroll down"), "Scroll down");
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn static_page_can_continue_after_the_first_wait_wait_scroll() {
    let page = Page::new(
        r#"<!doctype html><body style="height:calc(100vh + 2000px)">
        <p id="status" style="position:fixed">Choose the last fare</p>
        <label style="position:absolute;top:calc(100vh + 1200px)">
          <input type="checkbox" onchange="document.querySelector('#status').textContent='Complete'">
          Last fare
        </label>"#,
    );
    // Only the provider can choose the next scroll. Reserve the last
    // decision for the newly revealed row.
    let mut script = ["Wait", "Wait", "Scroll down"].into_iter();
    let adapter = Adapter::new(move |options| {
        if let Some(prefix) = script.next() {
            return choose(options, prefix);
        }
        if let Some(index) = options
            .iter()
            .position(|(_, label)| label.starts_with("Check ") && label.contains("Last fare"))
        {
            return index;
        }
        options
            .iter()
            .position(|(_, label)| label.starts_with("Scroll down") && label.contains("continue"))
            .expect("continuation on the offered scroll")
    });
    let mut client = adapter.client();
    let mut request = page.request("Choose the last fare.", json!({}));
    request["limits"]["max_provider_calls"] = json!(6);
    let outcome = run(&mut client, request, &[]);
    assert_verified(&mut client, &outcome);
    let calls = adapter.decisions.lock().unwrap();
    assert_eq!(calls.len(), 6);
    let first = label(&calls[3], "Scroll down");
    assert!(
        first.contains("continue now") && first.contains("3 decisions"),
        "{first}"
    );
    assert_eq!(calls[3]["selected"], first);
    assert_eq!(label(&calls[3], "Wait"), "Wait for a changing page");
    let continued = label(&calls[4], "Scroll down");
    assert!(continued.contains("continue now") && continued.contains("2 decisions"));
    assert!(!continued.contains("Two waits"));
    assert_ordinary(&calls[5]);
    assert!(
        calls
            .iter()
            .all(|c| c["request"]["state"]["page"].get("find").is_none())
    );
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn conditional_radio_choice_keeps_the_same_advice_across_order_and_goal_changes() {
    let air = r#"<label><input type="radio" name="ship" onchange="document.querySelector('#status').textContent='Complete'">Air</label>"#;
    let ground = r#"<label><input type="radio" name="ship">Ground</label>"#;
    let mut guidance = None;
    for (first, second) in [(air, ground), (ground, air)] {
        for goal in [
            "Choose Ground if it arrives by Friday, otherwise Air.",
            "Choose Air if Ground arrives after Friday, otherwise Ground.",
            "Choose the earlier delivery.",
        ] {
            let page = Page::new(&format!(
                r#"<!doctype html>
              <label><input type="checkbox" onchange="document.querySelector('main').hidden=false">Details</label>
              <output id="status">Ready</output>
              <main hidden>{first}{second}<p style="margin-top:200vh">Ground arrives Saturday</p></main>"#
            ));
            let adapter = Adapter::priorities(vec![r#"Check "Details""#, r#"Click "Air""#]);
            let mut client = adapter.client();
            let mut request = page.request(&format!("Open Details. {goal}"), json!({}));
            request["find"] = json!("arrives");
            let outcome = run(&mut client, request, &[]);
            assert_verified(&mut client, &outcome);
            let calls = adapter.decisions.lock().unwrap();
            assert_eq!(calls.len(), 2);
            assert!(
                calls[0]["request"]["state"]["page"]
                    .get("choice_guidance")
                    .is_none()
            );
            let state = &calls[1]["request"]["state"]["page"];
            assert!(state["find"]["matches"].to_string().contains("Saturday"));
            if goal == "Choose the earlier delivery." {
                assert!(state.get("choice_guidance").is_none());
                continue;
            }
            let advice = state["choice_guidance"].as_str().unwrap();
            assert_eq!(guidance.get_or_insert_with(|| advice.to_owned()), advice);
            assert!(!advice.contains("Air") && !advice.contains("Ground"));
        }
    }
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn repeated_idle_wait_is_omitted_only_until_the_next_scroll() {
    let page = Page::new(
        r#"<!doctype html><body style="height:500vh">
        <aside style="position:fixed"><p id="status">Pending</p>
        <label><input type="checkbox" onchange="document.querySelector('#status').textContent='Complete'">Confirm</label></aside>"#,
    );
    let mut script = [
        "Wait",
        "Wait",
        "Scroll down",
        "Scroll down",
        "Wait",
        "Scroll down",
        "Wait",
        "Check",
    ]
    .into_iter();
    let adapter = Adapter::new(move |options| choose(options, script.next().unwrap()));
    let mut client = adapter.client();
    let observed = run(
        &mut client,
        page.request("Inspect results and confirm.", json!({})),
        &[],
    );
    assert_verified(&mut client, &observed);
    let calls = adapter.decisions.lock().unwrap();
    assert_eq!(calls.len(), 8);
    for (i, call) in calls.iter().enumerate() {
        let has_wait = call["request"]["questions"]["action"]["criteria"]
            .as_object()
            .unwrap()
            .values()
            .any(|v| v.as_str().unwrap().starts_with("Wait"));
        assert_eq!(has_wait, !matches!(i, 5 | 7), "request {}", i + 1);
    }
    assert_eq!(calls[5]["selected"], label(&calls[5], "Scroll down"));
    assert_eq!(calls[7]["selected"], label(&calls[7], "Check"));
}
