// The peer injects events at a specific read boundary, never by racing a sleep.
#[derive(Clone, Copy, PartialEq)]
enum InputRace {
    CompletedGet,
    Dom,
    DomThenWrite,
    LostProof,
    ReplacedFrame,
    CleanupGet,
    ExpiredGet,
    Unlinked,
}

fn run_input_race(race: InputRace) -> BrowserResult<()> {
    const URL: &str = "http://127.0.0.1:8080/counter/";
    let mut reads = 0;
    let mut inspected = false;
    let (result, requests) = stub_navigation_with_events(
        ExistingTabPresentation::Foreground,
        None,
        json!({}),
        None,
        move |request| {
            let expression = request["params"]["expression"].as_str().unwrap_or_default();
            let reply = |result: Value| json!({"id":request["id"],"result":result});
            let mut messages = Vec::new();
            let result = match request["method"].as_str()? {
                "Page.getFrameTree" => {
                    let frame = if inspected && race == InputRace::ReplacedFrame {
                        "replaced"
                    } else {
                        "main"
                    };
                    json!({"frameTree":{"frame":{"id":frame,"loaderId":"old","url":URL}}})
                }
                "Page.createIsolatedWorld" => json!({"executionContextId":17}),
                "Runtime.evaluate" if expression.starts_with(OBSERVE) => {
                    let inspect = expression.ends_with(", true)");
                    inspected |= inspect;
                    if !inspect {
                        reads += 1;
                        if reads == 1 && race == InputRace::CompletedGet {
                            messages.extend(input_get_events());
                        }
                        if reads == 2 && race == InputRace::DomThenWrite {
                            messages.extend([
                                json!({"method":"Network.requestWillBeSent","sessionId":"owned-session","params":{
                                    "requestId":"post","type":"XHR","request":{"url":"http://127.0.0.1:8080/save","method":"POST"}}}),
                                json!({"method":"Network.loadingFinished","sessionId":"owned-session","params":{"requestId":"post"}}),
                            ]);
                        }
                    }
                    // For the network race even the comparison read would still
                    // agree. The completed GET alone must invalidate the snapshot.
                    let changed =
                        inspect && matches!(race, InputRace::Dom | InputRace::DomThenWrite);
                    let text = if reads > 1 || changed {
                        "updated"
                    } else {
                        "initial"
                    };
                    json!({"result":{"value":{"url":URL,"text":text,"choices":[]}}})
                }
                "Runtime.evaluate" if expression.ends_with("&& location.href") => {
                    json!({"result":{"value":URL}})
                }
                "Runtime.evaluate"
                    if expression == "globalThis.__matrixReadiness?.stop(); true" =>
                {
                    if reads == 1 && matches!(race, InputRace::CleanupGet | InputRace::ExpiredGet) {
                        messages.extend(input_get_events());
                    }
                    json!({"result":{"value":true}})
                }
                "Runtime.evaluate" if expression.contains("__matrixReadiness?.progress()") => {
                    json!({"result":{"value":"pending"}})
                }
                "Runtime.evaluate" if expression.contains("__matrixReadiness?.sample()") => {
                    let status = if race == InputRace::ExpiredGet {
                        "pending"
                    } else {
                        "ready"
                    };
                    json!({"result":{"value":status}})
                }
                "Runtime.evaluate" if expression.contains("__matrixReadiness?.matches(") => {
                    json!({"result":{"value":race != InputRace::LostProof}})
                }
                "Runtime.evaluate"
                    if race == InputRace::Unlinked && expression.contains("const install =") =>
                {
                    json!({"result":{"value":"unrelated"}})
                }
                "Runtime.evaluate" => json!({"result":{"value":true}}),
                _ => return None,
            };
            messages.push(reply(result));
            Some(messages)
        },
        |page| {
            page.track_navigation_announcements();
            page.set_navigation_goal("Read status");
            page.world = Some(17);
            page.world_loader = Some("old".into());
            page.observed_url = URL.into();
            page.prepare_input_window("fill", "field", &|| Ok(()))?;
            let mut window = page.input_window.take().expect("missing input observer");
            // Move dispatch back without sleeping to put the advisory GET
            // budget in the past while the required network budget stays live.
            let dispatched = if race == InputRace::ExpiredGet {
                Instant::now() - Duration::from_millis(1001)
            } else {
                Instant::now()
            };
            page.settle_input(&mut window, dispatched, &|| Ok(()))?;
            page.input_window = Some(window);
            let snapshot = page.snapshot_guarded(&|| Ok(()));
            assert!(page.input_window.is_none() && page.cdp.action_reads.is_none());
            snapshot
        },
    )?;
    assert!(!requests.iter().any(|r| {
        r["method"]
            .as_str()
            .is_some_and(|m| m.starts_with("Input."))
    }));
    let observations: Vec<_> = requests
        .iter()
        .filter_map(|r| r["params"]["expression"].as_str())
        .filter(|expression| expression.starts_with(OBSERVE))
        .collect();
    assert_eq!(
        observations
            .iter()
            .filter(|e| !e.ends_with(", true)"))
            .count(),
        if matches!(
            race,
            InputRace::ReplacedFrame | InputRace::ExpiredGet | InputRace::Unlinked
        ) {
            1
        } else {
            2
        }
    );
    assert!(observations.len() <= 4);
    if race == InputRace::Unlinked {
        assert_eq!(observations.len(), 1);
        assert_eq!(result?["text"], "initial");
        return Ok(());
    }
    let progress = requests
        .iter()
        .filter(|r| {
            r["params"]["expression"]
                .as_str()
                .is_some_and(|s| s.contains("__matrixReadiness?.progress()"))
        })
        .count();
    if race == InputRace::ReplacedFrame {
        assert_eq!(observations.len(), 2);
        assert_eq!(
            result.unwrap_err().to_string(),
            "document changed before final checks"
        );
        return Ok(());
    }
    if race == InputRace::ExpiredGet {
        assert_eq!(progress, 0);
        assert_eq!(result?["text"], "initial");
        return Ok(());
    }
    if race == InputRace::CleanupGet {
        assert!(progress > 0, "missing conservative poll after cleanup");
    }
    if race == InputRace::DomThenWrite {
        assert_eq!(
            result.unwrap_err().to_string(),
            "document changed during observation"
        );
    } else {
        assert_eq!(result?["text"], "updated");
    }
    Ok(())
}

#[test]
fn input_snapshot_rechecks_a_get_completed_inside_the_read() -> BrowserResult<()> {
    run_input_race(InputRace::CompletedGet)
}

#[test]
fn input_snapshot_rechecks_visible_dom_without_network() -> BrowserResult<()> {
    run_input_race(InputRace::Dom)
}

#[test]
fn input_snapshot_shares_one_retry_between_dom_and_writes() -> BrowserResult<()> {
    run_input_race(InputRace::DomThenWrite)
}

#[test]
fn input_snapshot_rejects_lost_readiness_despite_identical_dom() -> BrowserResult<()> {
    run_input_race(InputRace::LostProof)
}

fn input_get_events() -> [Value; 3] {
    let get = json!({"url":"http://127.0.0.1:8080/items","method":"GET"});
    [
        json!({"method":"Network.requestWillBeSent","sessionId":"owned-session","params":{
                                    "requestId":"get","frameId":"main","loaderId":"old","type":"Fetch","request":get}}),
        json!({"method":"Fetch.requestPaused","sessionId":"owned-session","params":{
                                    "requestId":"pause","networkId":"get","frameId":"main","resourceType":"Fetch","request":get}}),
        json!({"method":"Network.loadingFinished","sessionId":"owned-session","params":{"requestId":"get"}}),
    ]
}

#[test]
fn input_snapshot_rejects_same_loader_replaced_frame_after_inspection() -> BrowserResult<()> {
    run_input_race(InputRace::ReplacedFrame)
}

#[test]
fn input_snapshot_waits_for_a_get_racing_observer_cleanup() -> BrowserResult<()> {
    run_input_race(InputRace::CleanupGet)
}

#[test]
fn input_snapshot_does_not_restart_expired_advisory_get_budget() -> BrowserResult<()> {
    run_input_race(InputRace::ExpiredGet)
}

#[test]
fn input_snapshot_keeps_unlinked_fields_on_the_normal_document_check() -> BrowserResult<()> {
    run_input_race(InputRace::Unlinked)
}

#[test]
fn input_snapshot_needs_the_full_quiet_interval() {
    let start = Instant::now();
    let wait = NetworkWait::Input(start);
    for (ms, expected) in [(149, false), (150, true), (151, true)] {
        assert_eq!(
            wait.quiet_window_complete(start + Duration::from_millis(ms), start, None, true),
            expected
        );
    }
}
