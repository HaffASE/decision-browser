// The peer injects events at a specific read boundary, never by racing a sleep.
#[derive(Clone, Copy, PartialEq)]
enum InputRace {
    CompletedGet,
    Dom,
    DomThenWrite,
    LostProof,
    ReplacedFrame,
    CleanupGet,
    MissingObserver,
    ObserverException,
    ExpiredGet,
    Unlinked,
    Incomplete(&'static str),
    SampleWrite,
    UiWrite,
    StreamingGet,
    Progress(ProgressRace),
}

#[derive(Clone, Copy, PartialEq)]
enum ProgressRace {
    Clean,
    PostDuringPrime,
    Timeout,
    GetCompleted,
    AfterReply,
}

fn run_input_race(race: InputRace) -> BrowserResult<()> {
    const URL: &str = "http://127.0.0.1:8080/counter/";
    let mut reads = 0;
    let mut inspected = false;
    let mut sampled = false;
    let mut polls = 0;
    // The peer timestamps the probes and first full observation. The test
    // thread marks the start of the second quiet interval independently.
    let (record, times) = std::sync::mpsc::channel();
    let second_start = std::cell::OnceCell::new();
    let (result, requests) = stub_navigation_with_events(
        ExistingTabPresentation::Foreground,
        None,
        json!({}),
        None,
        move |request| {
            let expression = request["params"]["expression"].as_str().unwrap_or_default();
            let probe = expression.strip_prefix(INPUT_PROBE).unwrap_or_default();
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
                "Runtime.evaluate"
                    if expression.starts_with(RETAINED_OBSERVE)
                        && race == InputRace::MissingObserver =>
                {
                    json!({"result":{"value":null}})
                }
                "Runtime.evaluate"
                    if expression.starts_with(RETAINED_OBSERVE)
                        && race == InputRace::ObserverException =>
                {
                    json!({"exceptionDetails":{"text":"observation failed"}})
                }
                "Runtime.evaluate"
                    if expression.starts_with(OBSERVE)
                        || expression.starts_with(RETAINED_OBSERVE) =>
                {
                    let inspect = expression.ends_with(", true)");
                    inspected |= inspect;
                    if !inspect {
                        reads += 1;
                        if reads == 1 && matches!(race, InputRace::Progress(_)) {
                            record.send(Instant::now()).unwrap();
                        }
                        if reads == 1 && race == InputRace::CompletedGet {
                            messages.extend(input_get_events());
                        }
                        if reads == 2 && race == InputRace::DomThenWrite {
                            messages.extend(input_post_events());
                        }
                        if reads == 1 && race == InputRace::StreamingGet {
                            // Only complete the stream inside the first full read,
                            // when its original advisory budget should be spent.
                            let [_, _, finished] = input_get_events();
                            messages.push(finished);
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
                    let mut state = json!({"url":URL,"text":text,"choices":[]});
                    if reads == 1
                        && let InputRace::Incomplete(flag) = race
                    {
                        // Both reads agree. Only the flag invalidates the proof.
                        state[flag] = json!(true);
                    }
                    json!({"result":{"value":state}})
                }
                "Runtime.evaluate" if expression.ends_with("&& location.href") => {
                    json!({"result":{"value":URL}})
                }
                "Runtime.evaluate" if probe == "?.stop(); true" => {
                    if reads == 1 && matches!(race, InputRace::CleanupGet | InputRace::ExpiredGet) {
                        messages.extend(input_get_events());
                    }
                    json!({"result":{"value":true}})
                }
                "Runtime.evaluate" if probe.starts_with("?.progress()") => {
                    if let InputRace::Progress(interruption) = race {
                        polls += 1;
                        record.send(Instant::now()).unwrap();
                        match (interruption, polls) {
                            (ProgressRace::PostDuringPrime, 1) => {
                                messages.extend(input_post_events())
                            }
                            // Omit this reply. The client's bounded poll expires
                            // without sleeping or delaying later peer commands.
                            (ProgressRace::Timeout, 2) => return Some(Vec::new()),
                            (ProgressRace::AfterReply, 2) => {
                                let [_, _, finished] = input_get_events();
                                return Some(vec![
                                    reply(json!({"result":{"value":"ready"}})),
                                    finished,
                                ]);
                            }
                            (ProgressRace::GetCompleted, 2) => {
                                let [_, _, finished] = input_get_events();
                                messages.push(finished);
                            }
                            _ => {}
                        }
                        messages.push(reply(json!({"result":{"value":"ready"}})));
                        return Some(messages);
                    }
                    if race == InputRace::StreamingGet {
                        // Deliver the chunk after the reply so the loopback socket
                        // need not deliver two packets in the short probe budget.
                        return Some(vec![
                            reply(json!({"result":{"value":"pending"}})),
                            json!({"method":"Network.dataReceived","sessionId":"owned-session",
                                "params":{"requestId":"get","dataLength":128}}),
                        ]);
                    }
                    json!({"result":{"value":"pending"}})
                }
                "Runtime.evaluate" if expression.contains("__matrixSettle?.poll()") => {
                    messages.extend(input_post_events());
                    json!({"result":{"value":"ready"}})
                }
                "Runtime.evaluate" if probe.starts_with("?.sample()") => {
                    if !sampled {
                        sampled = true;
                        match race {
                            InputRace::SampleWrite => messages.extend(input_post_events()),
                            InputRace::StreamingGet | InputRace::Progress(_) => {
                                let [start, paused, _] = input_get_events();
                                messages.extend([start, paused]);
                            }
                            _ => {}
                        }
                    }
                    let status = if race == InputRace::ExpiredGet {
                        "pending"
                    } else {
                        "ready"
                    };
                    json!({"result":{"value":status}})
                }
                "Runtime.evaluate" if probe.starts_with("?.matches(") => {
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
            if race == InputRace::UiWrite {
                page.wait_for_ui(UiProbe::Combobox, &|| Ok(()))?;
                assert!(!page.cdp.still_settled());
            }
            let ui_end = Instant::now();
            page.settle_input(&mut window, dispatched, &|| Ok(()))?;
            if race == InputRace::UiWrite {
                assert!(ui_end.elapsed() >= Duration::from_millis(150));
            }
            if matches!(
                race,
                InputRace::SampleWrite | InputRace::UiWrite | InputRace::StreamingGet
            ) {
                assert!(!window.fast, "traffic during sample must revoke credit");
            }
            if race == InputRace::StreamingGet {
                for (ms, expected) in [(999, true), (1000, false), (1001, false)] {
                    assert_eq!(
                        window.tracks_reads(dispatched + Duration::from_millis(ms)),
                        expected,
                        "advisory cutoff at {ms} ms"
                    );
                }
            }
            page.input_window = Some(window);
            second_start.set(Instant::now()).unwrap();
            let snapshot = page.snapshot_guarded(&|| Ok(()));
            if race == InputRace::StreamingGet {
                let elapsed = dispatched.elapsed();
                assert!(
                    (Duration::from_secs(1)..Duration::from_millis(1750)).contains(&elapsed),
                    "pending stream must use the original one-second budget, took {elapsed:?}"
                );
            }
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
        .filter(|expression| {
            expression.starts_with(OBSERVE) || expression.starts_with(RETAINED_OBSERVE)
        })
        .collect();
    if race == InputRace::MissingObserver {
        assert_eq!(observations.len(), 4);
        for [short, full] in observations.as_chunks::<2>().0 {
            assert!(short.starts_with(RETAINED_OBSERVE));
            assert!(full.starts_with(OBSERVE));
            assert_eq!(
                short.strip_prefix(RETAINED_OBSERVE),
                full.strip_prefix(OBSERVE)
            );
        }
        assert!(!observations[0].ends_with(", true)") && observations[2].ends_with(", true)"));
        assert_eq!(result?["text"], "initial");
        return Ok(());
    }
    assert!(observations.iter().all(|e| e.starts_with(RETAINED_OBSERVE)));
    if race == InputRace::ObserverException {
        assert_eq!(observations.len(), 1);
        assert_eq!(result.unwrap_err().to_string(), "matrix evaluation failed");
        return Ok(());
    }
    assert_eq!(
        observations
            .iter()
            .filter(|e| !e.ends_with(", true)"))
            .count(),
        if matches!(
            race,
            InputRace::ReplacedFrame
                | InputRace::ExpiredGet
                | InputRace::Unlinked
                | InputRace::SampleWrite
                | InputRace::UiWrite
                | InputRace::StreamingGet
                | InputRace::Progress(_)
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
                .and_then(|s| s.strip_prefix(INPUT_PROBE))
                .is_some_and(|s| s.starts_with("?.progress()"))
        })
        .count();
    if let InputRace::Progress(interruption) = race {
        assert_eq!(result?["text"], "initial");
        assert_eq!(observations.len(), 2);
        let mut marks: Vec<_> = times.into_iter().collect();
        let observed = marks.pop().expect("missing initial full observation");
        assert_eq!(marks.len(), progress);
        let start = *second_start.get().unwrap();
        let prime = marks[0].duration_since(start);
        assert!(
            prime >= Duration::from_millis(130),
            "early prime at {prime:?}"
        );
        assert!(observed.duration_since(start) >= Duration::from_millis(150));
        match interruption {
            ProgressRace::Clean => {
                assert_eq!(progress, 2);
                if timing_gates() {
                    assert!(
                        prime < Duration::from_millis(150),
                        "missed overlap at {prime:?}"
                    );
                }
                assert!(marks[1].duration_since(start) >= Duration::from_millis(150));
            }
            ProgressRace::PostDuringPrime => {
                assert_eq!(progress, 1);
                assert!(observed.duration_since(marks[0]) >= Duration::from_millis(150));
            }
            ProgressRace::Timeout | ProgressRace::GetCompleted | ProgressRace::AfterReply => {
                // The interrupted second poll must not complete the pair or
                // count as the first sample of the replacement pair.
                assert_eq!(progress, 4);
                assert!(marks[3].duration_since(marks[2]) >= STATE_POLL);
            }
        }
        return Ok(());
    }
    if matches!(
        race,
        InputRace::SampleWrite | InputRace::UiWrite | InputRace::StreamingGet
    ) {
        assert_eq!(observations.len(), 2);
        assert_eq!(progress > 0, race == InputRace::StreamingGet);
        assert_eq!(result?["text"], "initial");
        return Ok(());
    }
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
#[ignore = "requires installed sandboxed Chrome"]
fn input_snapshot_preserves_strict_form_checks_after_input() -> BrowserResult<()> {
    with_timing_page(|page| {
        page.enable_strict_forms();
        page.cdp.evaluate(
            r#"(() => {
              document.body.innerHTML = '<form><label>Search<input required></label><button>Save</button></form>';
              document.querySelector('input').oninput = () => {
                document.querySelector('button').disabled = true;
              };
              return true;
            })()"#,
            &page.session,
        )?;
        let state = page.snapshot()?;
        let field = offered_control(&state, "Search")?.expect("missing field");
        let button = offered_control(&state, "Save")?.expect("missing submit");
        assert!(page.strict_submit_available(&button) && page.strict_enter_available(&field));
        page.watch_next_input();
        page.act("fill", &field, Some("example"))?;
        assert!(page.input_window.is_none() && page.cdp.action_reads.is_none());
        let state = page.snapshot_guarded(&|| Ok(()))?;
        assert!(!page.strict_submit_available(&button) && !page.strict_enter_available(&field));
        assert!(state.get("submitTargets").is_none() && state.get("enterTargets").is_none());
        Ok(())
    })
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn input_snapshot_keeps_both_windows_for_a_revealed_select_result() -> BrowserResult<()> {
    with_timing_page(|page| {
        page.cdp.evaluate(
            r#"(() => {
              document.body.innerHTML = '<form id="__matrixReadiness"><input name="stop"></form>' +
                '<select aria-label="Category" aria-controls="results"><option>A</option><option>B</option></select>' +
                '<div id="results" hidden>Cached</div>';
              const results = document.getElementById('results');
              document.querySelector('select').onchange = () => {
                results.setAttribute('aria-busy', 'true');
                results.hidden = false;
                results.removeAttribute('aria-busy');
              };
              return true;
            })()"#,
            &page.session,
        )?;
        let target = offered_control(&page.snapshot()?, "Category")?.expect("missing select");
        let before = page.phase_timings().settle;
        page.watch_next_input();
        page.act("select", &target, Some("B"))?;
        assert!(!page.input_window.as_ref().expect("missing probe").fast);
        let state = page.snapshot_guarded(&|| Ok(()))?;
        assert!(state["text"].as_str().unwrap().contains("Cached"));
        assert!(page.phase_timings().settle - before >= Duration::from_millis(300));
        Ok(())
    })
}

#[test]
fn input_snapshot_missing_observer_uses_full_source_for_both_live_scans() -> BrowserResult<()> {
    run_input_race(InputRace::MissingObserver)
}

#[test]
fn input_snapshot_does_not_retry_a_failed_observer() -> BrowserResult<()> {
    run_input_race(InputRace::ObserverException)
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

fn input_post_events() -> [Value; 2] {
    [
        json!({"method":"Network.requestWillBeSent","sessionId":"owned-session","params":{
                                    "requestId":"post","type":"XHR","request":{"url":"http://127.0.0.1:8080/save","method":"POST"}}}),
        json!({"method":"Network.loadingFinished","sessionId":"owned-session","params":{"requestId":"post"}}),
    ]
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

#[test]
fn input_snapshot_falls_back_for_oversized_state() -> BrowserResult<()> {
    run_input_race(InputRace::Incomplete("oversized"))
}

#[test]
fn input_snapshot_falls_back_for_truncated_text() -> BrowserResult<()> {
    run_input_race(InputRace::Incomplete("textTruncated"))
}

#[test]
fn input_snapshot_falls_back_for_truncated_depth() -> BrowserResult<()> {
    run_input_race(InputRace::Incomplete("depthTruncated"))
}

#[test]
fn input_snapshot_revokes_credit_for_post_completed_inside_first_sample() -> BrowserResult<()> {
    run_input_race(InputRace::SampleWrite)
}

#[test]
fn input_snapshot_bounds_streaming_get_and_ignores_completion_after_cutoff() -> BrowserResult<()> {
    run_input_race(InputRace::StreamingGet)
}

#[test]
fn input_snapshot_post_inside_ui_poll_restarts_the_whole_window() -> BrowserResult<()> {
    run_input_race(InputRace::UiWrite)
}

#[test]
fn input_snapshot_primes_progress_before_the_second_quiet_interval_ends() -> BrowserResult<()> {
    run_input_race(InputRace::Progress(ProgressRace::Clean))
}

#[test]
fn input_snapshot_post_during_prime_restarts_the_full_quiet_interval() -> BrowserResult<()> {
    run_input_race(InputRace::Progress(ProgressRace::PostDuringPrime))
}

#[test]
fn input_snapshot_requires_a_new_pair_after_progress_timeout() -> BrowserResult<()> {
    run_input_race(InputRace::Progress(ProgressRace::Timeout))
}

#[test]
fn input_snapshot_requires_a_new_pair_when_get_finishes_during_progress() -> BrowserResult<()> {
    run_input_race(InputRace::Progress(ProgressRace::GetCompleted))
}

#[test]
fn input_snapshot_rechecks_a_get_drained_after_the_second_progress_reply() -> BrowserResult<()> {
    run_input_race(InputRace::Progress(ProgressRace::AfterReply))
}
