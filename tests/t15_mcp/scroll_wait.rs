//! Inspect the WAIT choice sent to the local provider after real wheel input.
use super::*;

fn wait_label(call: &Value) -> &str {
    call["request"]["questions"]["action"]["criteria"]
        .as_object()
        .unwrap()
        .values()
        .filter_map(Value::as_str)
        .find(|label| label.starts_with("Wait"))
        .unwrap()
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
    assert!(wait_label(&calls[5]).contains("unchanged"));
    for (index, batch) in [(3, "Batch 2"), (6, "Batch 3")] {
        assert_eq!(calls[index - 1]["selected"], "Scroll down");
        let call = &calls[index];
        let text = call["request"]["state"]["page"]["page"]["text"]
            .as_str()
            .unwrap();
        assert!(text.contains(batch), "{text}");
        let label = wait_label(call);
        assert!(label.contains("scroll down"), "{label}");
        assert_eq!(label.contains("cycle"), index == 6, "{label}");
        assert!(
            call["request"]["questions"]["action"]["criteria"]
                .as_object()
                .unwrap()
                .values()
                .any(|v| v == "Scroll down")
        );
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
    let label = wait_label(&calls[2]);
    assert!(
        label.contains("scroll position") && !label.contains("scroll down"),
        "{label}"
    );
    assert!(
        label.contains("find matches") && !label.contains("cycle"),
        "{label}"
    );
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn pending_fetch_without_a_busy_indicator_keeps_wait_available() {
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
            addEventListener('scroll', async () => {
                const response = await fetch('/results');
                document.querySelector('#status').textContent = await response.text();
            }, {once:true});
            </script>"#
                .into(),
        )
    });
    let page = Page {
        server,
        events: Default::default(),
    };
    let mut call = 0;
    let adapter = Adapter::new(move |options| {
        call += 1;
        if call == 4 {
            release.send(()).unwrap();
        }
        choose(options, if call == 1 { "Scroll down" } else { "Wait" })
    });
    let mut client = adapter.client();
    let observed = run(
        &mut client,
        page.request("Scroll and wait for the results.", json!({})),
        &[],
    );
    assert_verified(&mut client, &observed);
    let calls = adapter.decisions.lock().unwrap();
    assert!(calls.len() >= 4);
    for call in &calls[1..4] {
        assert_eq!(call["selected"], "Wait for a changing page");
    }
}
