// Exercise the real guarded snapshot path. Only the dedicated serial benchmark
// opts into upper latency bounds; loaded CI hosts still check the safety floors.
fn timing_gates() -> bool {
    std::env::var_os("DECISION_BROWSER_TIMING_GATES").as_deref() == Some("1".as_ref())
}

#[derive(Clone, Copy, PartialEq)]
enum TimingMode {
    Combined,
    Sequential,
    Fresh,
}

fn timed_control(page: &mut MatrixPage, effect: &str, mode: TimingMode) -> BrowserResult<Duration> {
    let select = effect == "select";
    let control = if select {
        r#"<select aria-label="Search" aria-controls="results"><option>First</option><option>Second</option></select>"#
    } else {
        r#"<input aria-label="Search" role="combobox" aria-controls="results" aria-expanded="false">"#
    };
    let action = if select {
        "results.setAttribute('aria-busy','true'); setTimeout(() => { results.textContent='Updated'; results.removeAttribute('aria-busy'); },25);"
    } else {
        effect
    };
    page.cdp.evaluate(
        &format!(
            r#"(() => {{
        document.body.innerHTML = '{control}<div id="results"></div>';
        const field = document.querySelector('[aria-controls]');
        const results = document.getElementById('results');
        const show = label => {{
            results.innerHTML = '<div role="option">' + label + '</div>';
            field.setAttribute('aria-expanded','true');
        }};
        field.addEventListener('{event}', () => {{
            field.dataset.count = String(+field.dataset.count + 1);
            {action}
        }});
        field.dataset.count = '0';
        return true;
    }})()"#,
            event = if select { "change" } else { "input" }
        ),
        &page.session,
    )?;
    let target =
        offered_control(&page.snapshot()?, "Search")?.ok_or_else(|| failure("missing input"))?;
    let before = page.phase_timings().settle;
    page.sequential_input_ui = mode == TimingMode::Sequential;
    page.watch_next_input();
    page.act(
        if select { "select" } else { "fill" },
        &target,
        Some("Second"),
    )?;
    let pending = page.cdp.action_reads.as_ref().expect("missing read ledger");
    let credit = page.input_window.as_mut().expect("missing input window");
    let network = action.contains("fetch(");
    assert_eq!(pending.saw_read(), network);
    if network {
        assert!(!credit.fast);
    } else if timing_gates() {
        assert!(credit.fast, "missing quiet credit for {effect}");
    }
    if mode == TimingMode::Fresh {
        credit.fast = false;
    }
    let state = page.snapshot_guarded(&|| Ok(()))?;
    let elapsed = page.phase_timings().settle - before;
    assert!(page.input_window.is_none() && page.cdp.action_reads.is_none());
    assert!(
        state["text"].as_str().unwrap().contains("Updated"),
        "{state}"
    );
    assert_eq!(
        page.eval("document.querySelector('[aria-controls]').dataset.count")?,
        "1"
    );
    assert!(
        elapsed
            >= Duration::from_millis(if network || mode == TimingMode::Fresh {
                300
            } else {
                150
            })
    );
    Ok(elapsed)
}

fn with_timing_page(test: impl FnOnce(&mut MatrixPage) -> BrowserResult<()>) -> BrowserResult<()> {
    let server = HttpProbe::start_with_route_delay(None, Duration::from_millis(250))?;
    run_navigation_scenario(
        &server.url,
        Duration::from_secs(60),
        &|| Ok(()),
        "Read results",
        true,
        test,
    )
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn action_timing_quiet_credit_is_single_use() -> BrowserResult<()> {
    with_timing_page(|page| {
        for effect in ["show('Updated')", "select"] {
            let first = timed_control(page, effect, TimingMode::Combined)?;
            let before = page.phase_timings().settle;
            page.snapshot_guarded(&|| Ok(()))?;
            let second = page.phase_timings().settle - before;
            eprintln!("[diagnostic] {effect} first={first:?} independent={second:?}");
            assert!(second >= Duration::from_millis(150));
            if timing_gates() {
                assert!(first < Duration::from_millis(300));
            }
        }
        Ok(())
    })
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn action_timing_pending_get_preserves_both_windows() -> BrowserResult<()> {
    with_timing_page(|page| {
        // A held body and a GET replacing visible options look alike until
        // the second response arrives. Neither may shorten the quiet windows.
        let g4 = timed_control(
            page,
            "show('Earlier'); fetch('/empty-route').then(() => show('Updated'));",
            TimingMode::Combined,
        )?;
        let n3 = timed_control(
            page,
            "show('Updated'); fetch('/slow-image').then(r => r.text());",
            TimingMode::Combined,
        )?;
        eprintln!("[diagnostic] G4={g4:?} N3={n3:?}");
        Ok(())
    })
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn action_timing_overlap_and_ablation() -> BrowserResult<()> {
    with_timing_page(|page| {
        let mut samples: [Vec<Duration>; 4] = std::array::from_fn(|_| Vec::with_capacity(5));
        for round in 0..5 {
            let mut order = [0, 1, 2, 3];
            if round % 2 != 0 {
                order.reverse();
            }
            for i in order {
                let effect = if i == 0 {
                    "setTimeout(() => show('Updated'),0)"
                } else {
                    "setTimeout(() => show('Updated'),120)"
                };
                let mode = match i {
                    2 => TimingMode::Fresh,
                    3 => TimingMode::Sequential,
                    _ => TimingMode::Combined,
                };
                samples[i].push(timed_control(page, effect, mode)?);
            }
        }
        eprintln!("[diagnostic] F2 raw {samples:?}");
        let [zero, delayed, fresh, sequential] = samples.map(|mut s| {
            s.sort();
            s[2]
        });
        eprintln!(
            "[diagnostic] F2 n=5 median settle 0ms={zero:?} 120ms={delayed:?} no_resume={fresh:?} sequential={sequential:?}"
        );
        if timing_gates() {
            assert!(delayed.abs_diff(zero) <= Duration::from_millis(50));
            assert!(fresh > delayed && sequential > delayed);
        }
        Ok(())
    })
}
