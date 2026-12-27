// Inserted only into the test module of two isolated git archives.
#[test]
#[ignore = "serial Chrome diagnostic"]
fn trace_action_readiness_pair() -> BrowserResult<()> {
    let server = HttpProbe::start_with_route_delay(None, Duration::from_millis(250))?;
    run_navigation_scenario(
        &server.url,
        Duration::from_secs(60),
        &|| Ok(()),
        "Read results",
        true,
        |page| {
            for (case, effect) in [
                ("F1", "show('Updated')"),
                ("F2-0", "setTimeout(() => show('Updated'),0)"),
                ("F2-120", "setTimeout(() => show('Updated'),120)"),
                (
                    "F3",
                    "panel.setAttribute('aria-busy','true'); setTimeout(() => { panel.textContent='Updated'; panel.removeAttribute('aria-busy'); },25)",
                ),
                (
                    "G4",
                    "show('Earlier'); fetch('/empty-route').then(() => show('Updated'))",
                ),
                (
                    "N3",
                    "show('Updated'); fetch('/slow-image').then(r => r.text())",
                ),
                ("timer250", "setTimeout(() => show('Updated'),250)"),
                ("timer450", "setTimeout(() => show('Updated'),450)"),
                ("timer750", "setTimeout(() => show('Updated'),750)"),
            ] {
                let (field, event, op) = if case == "F3" {
                    (
                        r#"<select aria-label="Search" aria-controls="panel"><option>First</option><option>Second</option></select>"#,
                        "change",
                        "select",
                    )
                } else {
                    (
                        r#"<input aria-label="Search" role="combobox" aria-controls="panel" aria-expanded="false">"#,
                        "input",
                        "fill",
                    )
                };
                page.cdp.evaluate(&format!(r#"(() => {{
                    document.body.innerHTML = '{field}<div id="panel"></div>';
                    const panel = document.getElementById('panel'), f = document.body.firstElementChild;
                    const show = text => {{
                        panel.innerHTML = '<div role="option">' + text + '</div>';
                        f.setAttribute('aria-expanded','true');
                    }};
                    f.dataset.count = '0';
                    f.addEventListener('{event}', () => {{
                        f.dataset.count = String(+f.dataset.count + 1);
                        {effect};
                    }});
                    return true;
                }})()"#), &page.session)?;
                let target = offered_control(&page.snapshot()?, "Search")?
                    .ok_or_else(|| failure("missing input"))?;
                /* opt-in */
                page.act(op, &target, Some("Second"))?;
                let snapshot = page.snapshot_guarded(&|| Ok(()))?;
                let useful = snapshot["text"].as_str().unwrap().contains("Updated");
                assert_eq!(
                    page.eval("document.body.firstElementChild.dataset.count")?,
                    "1"
                );
                let marks = WAITS.with_borrow_mut(std::mem::take);
                assert_eq!(marks[0].0, "dispatch");
                let start = marks[0].1;
                let read = marks.iter().find(|m| m.0 == "read").unwrap().1 - start;
                let windows = marks
                    .iter()
                    .filter(|m| matches!(m.0, "fresh" | "serve_until"))
                    .map(|m| m.1)
                    .collect::<Vec<_>>();
                let fresh = windows.len();
                let reused = marks.iter().any(|m| m.0 == "input");
                let timeline: Vec<_> = marks
                    .iter()
                    .map(|(name, t)| json!([name, (*t - start).as_micros()]))
                    .collect();
                eprintln!(
                    "[trace] {}",
                    json!({"case":case,"first_useful":useful,"timeline_us":timeline})
                );
                if !case.starts_with("timer") {
                    assert!(useful);
                }
                assert_eq!(marks.iter().filter(|m| m.0 == "read").count(), 1);
                if reused {
                    assert!(case.starts_with('F'));
                    assert_eq!(fresh, 0);
                    assert!(read >= Duration::from_millis(150));
                } else {
                    assert_eq!(fresh, 2);
                    assert!(windows[1] - windows[0] >= Duration::from_millis(150));
                    assert!(start + read - windows[1] >= Duration::from_millis(150));
                    assert!(read >= Duration::from_millis(300));
                }
            }
            Ok(())
        },
    )
}
