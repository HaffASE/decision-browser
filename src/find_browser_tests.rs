//! Real layout, isolated-world observation and dispatch checks for post-action find.
use super::*;

fn with_page(run: impl FnOnce(&mut MatrixPage) -> BrowserResult<()>) -> BrowserResult<()> {
    let fixture = crate::matrix_fixtures::start_settle("counter", Duration::ZERO)?;
    run_task_scenario(&fixture.url, Duration::from_secs(20), &|| Ok(()), |page| {
        page.snapshot()?;
        run(page)
    })
}

fn search(page: &mut MatrixPage, terms: &[&str]) -> BrowserResult<Value> {
    page.enable_find(&terms.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    let base = page.snapshot()?;
    assert!(base.get("find").is_none());
    Ok(page.find_observation().expect("find observation").clone())
}

fn texts(observation: &Value) -> Vec<&str> {
    observation["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["text"].as_str().unwrap())
        .collect()
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn find_keeps_sort_and_leading_entries_under_the_shared_metadata_limit() -> BrowserResult<()> {
    with_page(|page| {
        page.eval(
            r#"const wrap = x => '<div class="layout">'.repeat(10) + x + '</div>'.repeat(10);
               document.body.innerHTML = wrap('<button>Sort by: Recently updated</button>') +
                 [1,2,3,4,5].map(i => wrap('<p>Project ' + i + ' updated</p>')).join('');
               true"#,
        )?;
        let observed = search(page, &["Sort by", "Project"])?;
        assert_eq!(
            texts(&observed),
            [
                "Sort by: Recently updated",
                "Project 1 updated",
                "Project 2 updated",
                "Project 3 updated",
                "Project 4 updated"
            ]
        );
        assert_eq!(observed["truncated"], true);
        page.bind_find(&observed);
        page.eval("document.querySelector('button').textContent='Sort by: Stars'; true")?;
        assert!(!page.find_is_current(&|| Ok(()))?);
        Ok(())
    })
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn find_rejects_over_budget_metadata_including_escaped_attributes() -> BrowserResult<()> {
    with_page(|page| {
        page.eval(
            r#"document.body.innerHTML = '<div>'.repeat(20) + 'Project entry' + '</div>'.repeat(20);
               for (const el of document.querySelectorAll('div'))
                 el.dataset.note = String.fromCharCode(1).repeat(320);
               true"#,
        )?;
        page.enable_find(&["project".to_owned()]);
        page.snapshot()?;
        assert!(page.find_observation().is_none());
        Ok(())
    })
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn find_keeps_a_distant_price_even_if_the_heading_also_matches() -> BrowserResult<()> {
    with_page(|page| {
        page.eval(
            r#"document.body.innerHTML = '<h2>Shipping</h2><p>Price varies. ' +
            'x'.repeat(800) + ' Shipping $5.</p>'; true"#,
        )?;
        let result = search(page, &["price", "shipping"])?;
        assert!(
            texts(&result)
                .iter()
                .any(|text| text.contains("Shipping $5")),
            "{result}"
        );
        page.eval(
            r#"document.body.innerHTML = '<p>' + 'e\u0301'.repeat(300) +
            ' Shipping $42 ' + 'İ'.repeat(300) + '</p>'; true"#,
        )?;
        page.snapshot()?;
        let shifted = page.find_observation().unwrap();
        assert_eq!(shifted["coverage"], "complete");
        assert!(texts(shifted)[0].contains("Shipping $42"));
        Ok(())
    })
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn find_closed_ancestry_invalidates_a_previously_public_caption() -> BrowserResult<()> {
    with_page(|page| {
        page.eval(
            r#"document.body.innerHTML = '<h2>Account reference</h2><p>Shipping $5</p>'; true"#,
        )?;
        let result = search(page, &["shipping"])?;
        assert_eq!(texts(&result), ["Account reference — Shipping $5"]);
        page.bind_find(&result);
        assert!(page.find_is_current(&|| Ok(()))?);
        page.eval(
            r#"document.querySelector('h2').attachShadow({mode:'closed'}).innerHTML =
            '<slot aria-hidden="true"></slot>'; true"#,
        )?;
        assert!(!page.find_is_current(&|| Ok(()))?);
        page.snapshot()?;
        assert!(page.find_observation().is_none());
        Ok(())
    })
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn find_reads_offscreen_rows_without_moving_focus_scroll_or_controls() -> BrowserResult<()> {
    with_page(|page| {
        page.eval(
            r#"(() => {
            document.body.innerHTML = `
                <button id="stay">Stay</button>
                <table style="margin-top:250vh">
                    <tr><th>Method</th><th>Cost</th></tr>
                    <tr><td>Standard <span>ship</span><b>ping</b></td><td>$4.90</td></tr>
                    <tr><td>Express</td><td>$99.00</td></tr>
                </table>`;
            document.querySelector('#stay').focus();
            globalThis.events = [];
            for (const name of ['focusin','click','input','scroll'])
                document.addEventListener(name, () => events.push(name));
            return true;
        })()"#,
        )?;
        let before = page.snapshot()?;
        assert!(!before["text"].as_str().unwrap().contains("$4.90"));
        page.enable_find(&["SHIPPING".into()]);
        let after = page.snapshot_after_action_guarded(&|| Ok(()))?;
        assert_eq!(before, after);
        let search = page.find_observation().unwrap();
        assert_eq!(search["coverage"], "complete");
        assert_eq!(search["truncated"], false);
        let rows = texts(search);
        assert_eq!(rows.len(), 1, "{search}");
        assert!(
            rows[0].contains("Standard") && rows[0].contains("$4.90"),
            "{search}"
        );
        assert!(
            rows[0].contains("Cost") && !rows[0].contains("$99.00"),
            "{search}"
        );
        assert_eq!(
            page.eval("[scrollX,scrollY,document.activeElement.id,events]")?,
            json!([0, 0, "stay", []])
        );
        Ok(())
    })
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn find_searches_rendered_shadow_and_slot_text_once_and_excludes_private_content()
-> BrowserResult<()> {
    with_page(|page| {
        page.set_navigation_goal("Open details");
        page.eval(
            r#"(() => {
            document.body.innerHTML = `
                <div style="margin-top:210vh" id="host">
                    <span slot="shown">Token in slot</span>
                    <span slot="hidden">Token canary slot</span>
                    <span>Token canary unassigned</span>
                </div>
                <div id="closed"></div>
                <p aria-hidden="true">Token canary aria</p>
                <p hidden>Token canary hidden</p><p inert>Token canary inert</p>
                <div style="opacity:0"><p>Token canary opacity</p></div>
                <p style="visibility:hidden">Token canary visibility</p>
                <p contenteditable="true"><span>Token canary edit</span></p>
                <input value="Token canary value"><textarea>Token canary area</textarea>
                <select><option>Token canary option</option></select>
                <input type="password" value="Token canary pass">
                <div autocomplete="cc-number">Token canary card</div>
                <p title="Token canary title" data-label="Token canary data">Other</p>
                <iframe srcdoc="<p>Token canary subframe</p>"></iframe>
                <details><summary>Details</summary><p>Token in details</p></details>`;
            document.querySelector('#host').attachShadow({mode:'open'}).innerHTML =
                '<p>Token in shadow</p><p><slot name="shown"></slot></p>' +
                '<div aria-hidden="true"><slot name="hidden"></slot></div>';
            document.querySelector('#closed').attachShadow({mode:'closed'}).innerHTML =
                '<p>Token canary closed</p>';
            return true;
        })()"#,
        )?;
        let observed = search(page, &["token"])?;
        assert!(!observed.to_string().contains("canary"), "{observed}");
        let joined = texts(&observed).join("\n");
        assert_eq!(joined.matches("Token in slot").count(), 1, "{observed}");
        assert!(joined.contains("Token in shadow"), "{observed}");
        assert!(!joined.contains("Token in details"));
        page.eval("document.querySelector('details').open=true")?;
        page.snapshot()?;
        assert!(
            texts(page.find_observation().unwrap())
                .join("\n")
                .contains("Token in details")
        );
        Ok(())
    })
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn find_matches_literal_unicode_inline_text_without_crossing_product_boundaries()
-> BrowserResult<()> {
    with_page(|page| {
        page.eval(
            r#"document.body.innerHTML = `
            <section><h2>Guide</h2><p>Cafe&#x301; &nbsp; Версия manual</p><p><code>[v.2]*</code></p>
                <p>Version vX2</p></section>
            <ul><li>Orchid <span>Price</span> $30</li>
                <li>Lily <span>Price</span> $30</li></ul>
            <div><div>Alpha</div><div>Price</div><div>$42</div></div>
            <div><div>Beta</div><div>Price</div><div>$84</div></div>`; true"#,
        )?;
        let observed = search(page, &["CAFÉ    ВЕРСИЯ", "[v.2]*", "price"])?;
        let rows = texts(&observed);
        assert_eq!(rows.len(), 6, "{observed}");
        assert!(rows[4].contains("Alpha") && rows[4].contains("$42") && !rows[4].contains("$84"));
        assert!(rows[5].contains("Beta") && rows[5].contains("$84") && !rows[5].contains("$42"));
        assert!(
            rows[0].contains("Guide") && rows[0].contains("Версия") && rows[1].contains("[v.2]*"),
            "{observed}"
        );
        for (row, name, other) in [(rows[2], "Orchid", "Lily"), (rows[3], "Lily", "Orchid")] {
            assert!(
                row.contains(name) && row.contains("$30") && !row.contains(other),
                "{row}"
            );
        }
        Ok(())
    })
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn find_reserves_room_for_a_late_term_and_keeps_only_a_bounded_window() -> BrowserResult<()> {
    with_page(|page| {
        page.eval(
            r#"document.body.innerHTML = '<p>Price</p>'.repeat(150) +
            '<p>' + '🙂'.repeat(140000) + 'Rare freight $42' + '🚚'.repeat(400) + '</p>'; true"#,
        )?;
        let observed = search(page, &["price", "rare freight"])?;
        assert_eq!(observed["coverage"], "complete", "{observed}");
        assert_eq!(observed["truncated"], true);
        let rows = texts(&observed);
        assert!(rows.len() <= 6);
        assert_eq!(rows[0], "Price");
        assert!(rows[1].contains("Rare freight $42"), "{rows:?}");
        assert!(
            rows.iter()
                .all(|row| row.chars().count() <= 320 && !row.contains('�'))
        );
        assert!(serde_json::to_vec(&observed)?.len() <= 128 * 1024);
        Ok(())
    })
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn find_distinguishes_empty_results_from_a_partial_document_scan() -> BrowserResult<()> {
    with_page(|page| {
        // Isolate the search limits from the base observation's own oversized-document stop.
        let collector = include_str!("../assets/find_observation.js");
        for (markup, expected) in [
            ("'<p>Other facts</p>'", "complete"),
            ("'<span></span>'.repeat(10002)", "partial"),
            ("'<div>'.repeat(140)+'deep'+'</div>'.repeat(140)", "partial"),
            ("'<p>'+'x'.repeat(1000001)+'</p>'", "partial"),
        ] {
            let observed = page.eval(&format!(
                "document.body.innerHTML={markup}; ({collector})(['missing'])"
            ))?;
            assert_eq!(observed["coverage"], expected, "{markup}: {observed}");
            assert!(texts(&observed).is_empty());
        }
        let escaped = page.eval(&format!(
            r#"document.body.innerHTML='<pre>Price'+'\t'.repeat(47000)+'$5</pre>';
               ({collector})(['price'])"#
        ))?;
        assert_eq!(escaped["truncated"], true);
        assert!(texts(&escaped).is_empty());
        assert!(serde_json::to_vec(&escaped.to_string())?.len() < 128 * 1024);
        page.eval("document.querySelector('pre').style.marginTop = '210vh'; true")?;
        let omitted = search(page, &["price"])?;
        assert!(texts(&omitted).is_empty() && omitted["truncated"] == true);
        page.bind_find(&omitted);
        assert!(page.find_is_current(&|| Ok(()))?);
        page.eval("document.querySelector('pre').textContent = 'Price $8'; true")?;
        assert!(!page.find_is_current(&|| Ok(()))?);
        Ok(())
    })
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn find_background_activation_checks_current_and_stale_prices() -> BrowserResult<()> {
    with_page(|page| {
        page.background_focus_emulation_unavailable = true;
        page.eval(
            r#"document.body.innerHTML = '<label><input type="checkbox">Pick up</label>' +
                '<p style="margin-top:200vh">Shipping $5</p>'; true"#,
        )?;
        page.enable_find(&["shipping".to_owned()]);
        let base = page.snapshot()?;
        let target = base["choices"][0]["id"].as_str().unwrap();
        let result = page.find_observation().unwrap().clone();
        assert_eq!(texts(&result), ["Shipping $5"]);
        page.bind_find(&result);
        page.eval("document.querySelector('p').textContent='Shipping $8'; true")?;
        assert!(page.act("click", target, None).is_err());
        assert!(!page.input_started());
        assert_eq!(page.eval("document.querySelector('input').checked")?, false);
        page.clear_find_binding();
        let next = page.snapshot()?;
        let fresh = page.find_observation().unwrap().clone();
        page.bind_find(&fresh);
        page.act("click", next["choices"][0]["id"].as_str().unwrap(), None)?;
        assert_eq!(page.eval("document.querySelector('input').checked")?, true);
        Ok(())
    })
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn find_reports_truncation_only_when_a_record_is_dropped() -> BrowserResult<()> {
    with_page(|page| {
        page.eval(r#"document.body.innerHTML = '<p>Freight</p><p>Cost</p>'.repeat(3); true"#)?;
        let observed = search(page, &["Freight", "Cost"])?;
        assert_eq!(texts(&observed).len(), 6);
        assert_eq!(observed["truncated"], false);
        page.eval("document.body.insertAdjacentHTML('beforeend','<p>Freight</p>'); true")?;
        page.snapshot()?;
        let more = page.find_observation().unwrap();
        assert_eq!(more["matches"], observed["matches"]);
        assert_eq!(more["truncated"], true);
        assert_eq!(more["coverage"], "complete");
        // A fifth hit for one term still fits through the other term's queue.
        for frequent in ["Freight", "Cost"] {
            page.eval(&format!(
                "document.body.innerHTML = '<p>{frequent}</p>'.repeat(4) + '<p>Freight Cost</p>'; true"
            ))?;
            page.snapshot()?;
            let shared = page.find_observation().unwrap();
            let rows = texts(shared);
            assert_eq!(rows.len(), 5);
            assert!(rows.contains(&"Freight Cost"));
            assert_eq!(shared["truncated"], false);
        }
        page.eval(
            r#"document.body.innerHTML = '<p>Freight</p>'.repeat(5);
            document.body.lastElementChild.attachShadow({mode:'closed'}).innerHTML =
                '<slot aria-hidden="true"></slot>'; true"#,
        )?;
        page.snapshot()?;
        assert!(page.find_observation().is_none());
        Ok(())
    })
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn find_viewport_control_excludes_offscreen_end_of_a_single_text_node() -> BrowserResult<()> {
    with_page(|page| {
        page.eval(
            r#"document.body.innerHTML =
            '<p style="white-space:nowrap">Visible ' + 'f'.repeat(2000) + ' Far edge</p>'; true"#,
        )?;
        let collector = include_str!("../assets/find_observation.js");
        for (viewport, expected) in [(true, false), (false, true)] {
            let observation = page.eval(&format!(
                "({collector})(['visible', 'far edge'], {viewport})"
            ))?;
            let rows = texts(&observation).join(" ");
            assert!(rows.contains("Visible"), "{observation}");
            assert_eq!(rows.contains("Far edge"), expected, "{observation}");
        }
        Ok(())
    })
}

fn bind_first_price(page: &mut MatrixPage) -> BrowserResult<Value> {
    page.eval(
        r#"document.body.innerHTML = `
        <button id="choose" style="margin:60px">Choose</button>
        <input aria-label="Note" id="note">
        <p style="margin-top:200vh" id="first">Price $4</p>
        <p id="second">Price $12</p>`;
        globalThis.clicks=0;
        document.querySelector('#choose').addEventListener('click',()=>clicks++);
        true"#,
    )?;
    page.enable_find(&["price".into()]);
    let base = page.snapshot()?;
    let observed = page.find_observation().unwrap();
    assert_eq!(texts(observed).len(), 2);
    let first = &observed["matches"][0];
    let shown = json!({"scope":"loaded_document","coverage":observed["coverage"],
        "truncated":true,"matches":[{"kind":first["kind"],"text":first["text"]}]});
    page.bind_find(&shown);
    assert!(page.find_is_current(&|| Ok(()))?);
    Ok(base)
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn find_rechecks_only_the_shown_prefix_and_does_not_register_new_targets() -> BrowserResult<()> {
    with_page(|page| {
        let base = bind_first_price(page)?;
        let target = base["choices"][0]["id"].as_str().unwrap();
        let previous = page.eval("globalThis.__matrixNextId")?;
        page.eval(
            r#"document.querySelector('#second').textContent='Price $8';
            document.body.append(document.createElement('button')); true"#,
        )?;
        assert!(page.find_is_current(&|| Ok(()))?);
        assert_eq!(page.eval("globalThis.__matrixNextId")?, previous);
        page.eval("document.querySelector('#first').textContent='Price $9'; true")?;
        assert!(!page.find_is_current(&|| Ok(()))?);
        assert!(page.act("click", target, None).is_err());
        assert!(!page.input_started());
        assert_eq!(page.eval("clicks")?, 0);
        Ok(())
    })
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn find_invalidates_action_approval_when_only_the_offscreen_price_changes() -> BrowserResult<()> {
    with_page(|page| {
        let base = bind_first_price(page)?;
        let target = base["choices"][0]["id"].as_str().unwrap();
        let approval = page
            .capture_action_approval("click", target, None, &|| Ok(()))?
            .unwrap();
        page.revalidate_action_approval(&approval, None, &|| Ok(()))?;
        page.eval("document.querySelector('#first').textContent='Price $9'; true")?;
        assert!(
            page.revalidate_action_approval(&approval, None, &|| Ok(()))
                .is_err()
        );
        assert!(!page.input_started());
        assert_eq!(page.eval("clicks")?, 0);
        Ok(())
    })
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn find_stops_before_press_if_hover_closes_the_price_slot() -> BrowserResult<()> {
    with_page(|page| {
        let base = bind_first_price(page)?;
        let target = base["choices"][0]["id"].as_str().unwrap();
        page.eval(
            r#"document.querySelector('#choose').addEventListener('mouseover', () => {
            document.querySelector('#first').attachShadow({mode:'closed'}).innerHTML =
                '<slot aria-hidden="true"></slot>';
        }); true"#,
        )?;
        assert!(page.act("click", target, None).is_err());
        assert!(page.input_started());
        assert_eq!(page.eval("clicks")?, 0);
        Ok(())
    })
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn find_stops_before_press_if_hover_changes_the_price() -> BrowserResult<()> {
    with_page(|page| {
        let base = bind_first_price(page)?;
        let target = base["choices"][0]["id"].as_str().unwrap();
        page.eval(
            r#"document.querySelector('#choose').addEventListener('mouseover', () => {
            document.querySelector('#first').textContent='Price $9';
        }); true"#,
        )?;
        assert!(page.act("click", target, None).is_err());
        assert!(page.input_started());
        assert_eq!(
            page.eval("[document.querySelector('#first').textContent,clicks]")?,
            json!(["Price $9", 0])
        );
        Ok(())
    })
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn find_composes_with_generated_fill_and_rechecks_after_focus() -> BrowserResult<()> {
    with_page(|page| {
        let base = bind_first_price(page)?;
        let note = &base["choices"][1];
        let fill = MatrixPage::generated_fill_binding(&base, note);
        page.eval(
            r#"document.querySelector('#note').addEventListener('focus', () => {
            document.querySelector('#first').textContent='Price $9';
        }); true"#,
        )?;
        assert!(
            page.act_guarded_with_precondition(
                "fill",
                note["id"].as_str().unwrap(),
                Some("generated"),
                None,
                Some(&ActionPrecondition::GeneratedFill(fill)),
                &|| Ok(())
            )
            .is_err()
        );
        assert!(page.input_started());
        assert_eq!(page.eval("[document.querySelector('#first').textContent,document.querySelector('#note').value]")?,
            json!(["Price $9",""]));
        Ok(())
    })
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn find_pairs_columns_only_on_matching_unambiguous_rows() -> BrowserResult<()> {
    with_page(|page| {
        page.eval(
            r#"document.body.innerHTML = `<table style="margin-top:250vh">
                <thead><tr><th>Room</th><th>Day</th><th>Seats</th><th>Projector</th><th>Audio</th></tr></thead>
                <tbody>
                <tr><td>Other</td><td>Monday</td><td>40</td><td>Yes</td><td>No</td></tr>
                <tr><td>Ocean</td><td>Tuesday</td><td>28 seats</td><td>Yes</td><td>No</td></tr>
                <tr><td>Hill</td><td>Tuesday</td><td>32 seats</td><td>No</td><td>Yes</td></tr>
                </tbody></table>`; true"#,
        )?;
        let default_result = search(page, &["Tuesday", "projector"])?;
        let collector = include_str!("../assets/find_observation.js");
        let result = page.eval(&format!(
            "({collector})(['Tuesday','projector'],false,undefined,true)"
        ))?;
        assert_eq!(
            texts(&result),
            [
                "Room: Ocean | Day: Tuesday | Seats: 28 seats | Projector: Yes | Audio: No",
                "Room: Hill | Day: Tuesday | Seats: 32 seats | Projector: No | Audio: Yes",
            ]
        );
        assert!(
            result["matches"][0]["raw"]
                .as_str()
                .unwrap()
                .contains("28 seats | Yes | No")
        );
        let header = "Room | Day | Seats | Projector | Audio";
        let rows = texts(&result);
        assert_eq!(texts(&default_result), [rows[0], header, rows[1]]);
        assert_eq!(result["coverage"], default_result["coverage"]);
        assert_eq!(result["truncated"], default_result["truncated"]);
        // Matching a header alone must never manufacture matches in its data rows.
        let only = page.eval(&format!(
            "({collector})(['projector'],false,undefined,true)"
        ))?;
        assert_eq!(texts(&only), [header]);
        // Reformatting cannot erase the only occurrence of a literal.
        let spanning = page.eval(&format!(
            "({collector})(['Tuesday','Room | Day'],false,undefined,true)"
        ))?;
        assert_eq!(texts(&spanning), [rows[0], header, rows[1]]);
        // Even when only the first row fits, a change to its header must invalidate it.
        let shown = json!({"coverage":"complete","truncated":true,
            "matches":[{"kind":"row","text":result["matches"][0]["text"]}]});
        page.bind_find(&shown);
        assert!(page.find_is_current(&|| Ok(()))?);
        page.eval("document.querySelector('th:nth-child(4)').textContent='Screen'; true")?;
        assert!(!page.find_is_current(&|| Ok(()))?);
        page.clear_find_binding();
        page.eval("document.querySelector('th:nth-child(4)').hidden=true; true")?;
        page.snapshot()?;
        let hidden = page.find_observation().unwrap();
        assert_eq!(
            texts(hidden),
            [
                "Ocean | Tuesday | 28 seats | Yes | No",
                "Hill | Tuesday | 32 seats | No | Yes"
            ]
        );
        assert!(!hidden.to_string().contains("Screen"));

        // A separator in a cell must not shift the following columns.
        page.eval(
            "document.querySelector('th:nth-child(4)').hidden=false;
             document.querySelector('tbody tr:nth-child(2) td').textContent='Ocean | Annex'; true",
        )?;
        page.snapshot()?;
        let changed = texts(page.find_observation().unwrap());
        assert!(changed[0].contains(" — Ocean | Annex | Tuesday"));
        assert!(changed[1].contains("Screen: No"));

        // An unrelated table has an identical header but no matching data row.
        page.eval(
            "const copy = document.querySelector('table').cloneNode(true);
             copy.querySelector('tbody').remove(); document.body.append(copy); true",
        )?;
        let independent = page.eval(&format!(
            "({collector})(['screen','Tuesday'],false,undefined,true)"
        ))?;
        assert_eq!(
            texts(&independent)
                .iter()
                .filter(|s| **s == "Room | Day | Seats | Screen | Audio")
                .count(),
            1
        );
        Ok(())
    })
}
