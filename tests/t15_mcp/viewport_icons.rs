//! Exercise the post-action icon search through the loopback provider.
use super::*;

fn listing_matches(html: &str) -> Value {
    let page = Page::new(html);
    let adapter = Adapter::priorities(vec!["Wait"]);
    let mut client = adapter.client();
    let mut request = page.request("Read the listings.", json!({}));
    request["checks"] = json!([]);
    request["find"] = json!("stars | moons");
    let result = run(&mut client, request, &[]).result;
    let calls = adapter.decisions.lock().unwrap();
    assert_eq!(calls.len(), 2, "{result}");
    let find = &calls[1]["request"]["state"]["page"]["find"];
    assert_eq!(find["coverage"], "partial", "{find}");
    find["matches"].clone()
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn viewport_icons_match_distinct_cards_within_the_term_limit() {
    let matches = listing_matches(
        r#"<!doctype html><style>span{display:inline-block;width:94px;height:20px}</style>
        <article>Store A<span role="img" aria-label="4.6 stars"></span></article>
        <article>Store B<span role="img" aria-label="4.5 stars"></span></article>
        <article>Store C<span role="img" aria-label="4.6 stars"></span></article>
        <article>Store D<span role="img" aria-label="4.8 stars"></span></article>
        <article>Store E<span role="img" aria-label="4.9 stars"></span></article>"#,
    );
    assert_eq!(
        matches,
        json!([
            {"kind":"item","text":"Store A — 4.6 stars"},
            {"kind":"item","text":"Store B — 4.5 stars"},
            {"kind":"item","text":"Store C — 4.6 stars"},
            {"kind":"item","text":"Store D — 4.8 stars"}
        ])
    );
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn viewport_icons_prefer_card_titles_over_categories_and_nested_items() {
    let matches = listing_matches(
        r#"<!doctype html><style>
        span {display:inline-block;width:94px;height:20px} h3,p {margin:0}
        </style>
        <article><p>Sponsored</p><h3>Store A</h3><p>Coffee shop</p><span role="img" aria-label="4 stars"></span></article>
        <article><a href="/b">Store <b>B</b></a><p>Coffee shop</p><span role="img" aria-label="4 stars"></span></article>
        <article><h3><a href="/c">Store C</a></h3><div role="article">Offer</div><span role="img" aria-label="4 stars"></span></article>
        <article><button>Save</button>Store D<p>Coffee shop</p><span role="img" aria-label="4 stars"></span></article>"#,
    );
    assert_eq!(
        matches,
        json!([
            {"kind":"item","text":"Store A — 4 stars"},
            {"kind":"item","text":"Store B — 4 stars"},
            {"kind":"item","text":"Store C — 4 stars"},
            {"kind":"item","text":"Store D — 4 stars"}
        ])
    );
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn viewport_icons_deduplicate_across_blocks_only_in_the_same_card() {
    let matches = listing_matches(
        r#"<!doctype html><style>span {display:inline-block;width:94px;height:20px}</style>
        <section role="article"><h3><b>Store A</b> <b>4 STARS</b></h3><p>Cafe</p><span role="img" aria-label="4 stars"></span></section>
        <section role="article"><h3>Store B</h3><span role="img" aria-label="4 stars"></span></section>"#,
    );
    assert_eq!(
        matches,
        json!([
            {"kind":"heading","text":"Store A 4 STARS"},
            {"kind":"item","text":"Store B — 4 stars"}
        ])
    );
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn viewport_icons_keep_inline_titles_and_distinct_numeric_labels() {
    let matches = listing_matches(
        r#"<!doctype html><style>span {display:inline-block;width:94px;height:20px}</style>
        <article><h3>Store<br>A<span role="img" aria-label="4 stars"></span></h3></article>
        <article><h3>Store B<span role="img" aria-label="4 stars"></span></h3></article>
        <section role="article"><h3>Store C</h3><p>4.4 stars</p><span role="img" aria-label="4 stars"></span></section>"#,
    );
    assert_eq!(
        matches,
        json!([
            {"kind":"paragraph","text":"Store C — 4.4 stars"},
            {"kind":"item","text":"Store A — 4 stars"},
            {"kind":"item","text":"Store B — 4 stars"},
            {"kind":"item","text":"Store C — 4 stars"}
        ])
    );
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn viewport_icons_keep_ratings_across_deep_cards_with_short_attributes() {
    let matches = listing_matches(
        r#"<!doctype html><style>
        span {display:inline-block;width:94px;height:20px}
        </style><section id="results"></section><script>
          const wrap = body => '<div class="layout-wrapper">'.repeat(12) + body + '</div>'.repeat(12);
          document.querySelector('#results').innerHTML = wrap(['A', 'B', 'C', 'D'].map(
            (name, i) => '<div role="article">' + wrap('Place ' + name +
              '<span role="img" aria-label="4.' + i + ' stars"></span>') + '</div>'
          ).join(''));
        </script>"#,
    );
    assert_eq!(
        matches,
        json!([
            {"kind":"item","text":"Place A — 4.0 stars"},
            {"kind":"item","text":"Place B — 4.1 stars"},
            {"kind":"item","text":"Place C — 4.2 stars"},
            {"kind":"item","text":"Place D — 4.3 stars"}
        ])
    );
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn viewport_icons_preserve_overlay_card_names_and_skip_obscured_siblings() {
    let matches = listing_matches(
        r#"<!doctype html><style>
        [role=article]{position:relative} a{position:absolute;inset:0}
        [role=img]{display:inline-block;width:94px;height:20px;pointer-events:none}
        .covered{background:black}
        </style><div role="feed">
        <div role="article"><a href="/a"></a><div>Store A</div><div><span role="img" aria-label="4.6 stars"></span></div></div>
        <div role="article"><a class="covered" href="/b"></a><div>Store B</div><div><span role="img" aria-label="CANARY stars"></span></div></div>
        <div role="article"><a href="/hidden"></a><div>Hidden</div><div><span role="img" style="filter:opacity(0)" aria-label="CANARY stars"></span></div></div>
        <div role="article"><a href="/empty"></a><div>Empty</div><div><span role="img" style="width:0" aria-label="CANARY stars"></span></div></div>
        <div role="article"><a href="/c"></a><div>Store C</div><div><span role="img" aria-label="4.5 stars"></span></div></div>
        </div>"#,
    );
    assert_eq!(
        matches,
        json!([
            {"kind":"item","text":"Store A — 4.6 stars"},
            {"kind":"item","text":"Store C — 4.5 stars"}
        ])
    );
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn viewport_icons_never_displace_four_ordinary_text_matches() {
    let matches = listing_matches(
        r#"<!doctype html><style>span{display:inline-block;width:94px;height:20px}</style>
        <article>Store A<span role="img" aria-label="4.6 stars"></span></article>
        <p>1 stars</p><p>2 stars</p><p>3 stars</p><p>4 stars</p>"#,
    );
    assert_eq!(
        matches,
        json!([
            {"kind":"paragraph","text":"1 stars"},
            {"kind":"paragraph","text":"2 stars"},
            {"kind":"paragraph","text":"3 stars"},
            {"kind":"paragraph","text":"4 stars"}
        ])
    );
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn viewport_icons_report_incomplete_coverage_after_six_ordinary_matches() {
    let matches = listing_matches(
        r#"<!doctype html><style>span{display:inline-block;width:94px;height:20px}</style>
        <p>1 stars</p><p>2 stars</p><p>3 stars</p>
        <p>1 moons</p><p>2 moons</p><p>3 moons</p>
        <article>Store A<span role="img" aria-label="4.6 stars"></span></article>"#,
    );
    assert_eq!(matches.as_array().unwrap().len(), 6);
    assert!(!matches.to_string().contains("4.6 stars"));
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn viewport_icons_keep_text_and_verified_cards_when_the_next_card_exceeds_the_host_budget() {
    let matches = listing_matches(
        r#"<!doctype html><style>span{display:inline-block;width:94px;height:20px}</style>
        <article>Store A<span role="img" aria-label="4.6 stars"></span></article>
        <article>Store B<span role="img" aria-label="4.5 stars"></span></article>
        <article id="large">Store C<span role="img" aria-label="4.8 stars"></span></article>
        <script>large.dataset.description = 'x'.repeat(6000)</script>
        <p>About stars</p>"#,
    );
    assert_eq!(
        matches,
        json!([
            {"kind":"paragraph","text":"About stars"},
            {"kind":"item","text":"Store A — 4.6 stars"},
            {"kind":"item","text":"Store B — 4.5 stars"}
        ])
    );
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn find_keeps_requested_visible_icon_labels_with_their_listing() {
    let page = Page::new(
        r#"<!doctype html><style>[role=img]{display:inline-block;width:94px;height:20px}</style>
        <div role="feed" tabindex="-1"><div role="article" style="position:relative">
            <a href="/library" aria-label="Library" style="position:absolute;inset:0"><span style="position:absolute;width:1px;height:1px">Library</span></a>
            <div style="pointer-events:none"><div>Library</div><div><span role="img" aria-label="4.6 stars"><span aria-hidden="true">4.6</span></span> (83)</div></div>
        </div></div>
        <p><span role="img" aria-label="5 stars">5 stars</span></p>
        <p>2 stars<span role="img" aria-label="2 stars"></span></p>
        <div id="host"><span role="img" aria-label="3 stars"></span><span role="img" aria-label="Unrequested"></span></div>
        <script>host.attachShadow({mode:'open'}).innerHTML = '<slot></slot>';</script>"#,
    );
    let adapter = Adapter::priorities(vec!["Wait"]);
    let mut client = adapter.client();
    let mut request = page.request("Read the listing.", json!({}));
    request["checks"] = json!([]);
    request["find"] = json!("stars");
    let result = run(&mut client, request, &[]).result;
    let calls = adapter.decisions.lock().unwrap();
    assert_eq!(calls.len(), 2, "{result}");
    assert!(calls[0]["request"]["state"]["page"].get("find").is_none());
    let state = &calls[1]["request"]["state"]["page"];
    assert_eq!(
        state["find"]["matches"],
        json!([
            {"kind":"paragraph", "text":"5 stars"},
            {"kind":"paragraph", "text":"2 stars"},
            {"kind":"item", "text":"Library — 4.6 stars"}
        ]),
        "{state}"
    );
    assert!(
        !state["page"]["text"]
            .as_str()
            .unwrap()
            .contains("4.6 stars")
    );
    assert_eq!(state["find"]["coverage"], "partial");
    assert!(!calls[1].to_string().contains("Unrequested"));
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn viewport_icons_skip_nonpublic_or_unrendered_labels() {
    let page = Page::new(
        r#"<!doctype html><style>
        span{display:inline-block;width:94px;height:20px}
        .cover::before{content:'';position:absolute;inset:0;background:black}
        </style>
        <p>Library</p>
        <div hidden><span role="img" aria-label="stars CANARY_HIDDEN"></span></div>
        <div inert><span role="img" aria-label="stars CANARY_INERT"></span></div>
        <div aria-hidden="true"><span role="img" aria-label="stars CANARY_ARIA"></span></div>
        <div style="opacity:0"><span role="img" aria-label="stars CANARY_OPACITY"></span></div>
        <div contenteditable><span role="img" aria-label="stars CANARY_EDIT"></span></div>
        <div role="textbox"><span role="img" aria-label="stars CANARY_FIELD"></span></div>
        <div id="host"><span role="img" aria-label="stars CANARY_SLOT"></span></div>
        <div id="masked"><span role="img" aria-label="stars CANARY_MASKED_SLOT"></span></div>
        <span role="img" aria-labelledby="ref"></span><p id="ref" hidden>stars CANARY_REF</p>
        <span role="img" style="width:0" aria-label="stars CANARY_ZERO"></span>
        <span role="img" style="position:absolute;top:220vh" aria-label="stars CANARY_FAR"></span>
        <div style="overflow:hidden;height:0"><span role="img" aria-label="stars CANARY_CLIP"></span></div>
        <span role="img" tabindex="-1" aria-label="stars CANARY_FOCUS"></span>
        <div style="filter:opacity(0)"><span role="img" aria-label="stars CANARY_FILTER"></span></div>
        <article style="position:relative">
            <a href="/other" class="cover" style="position:absolute;inset:0"></a>
            <span role="img" style="pointer-events:none" aria-label="stars CANARY_PSEUDO"></span>
        </article>
        <article style="position:relative">
            <a href="/other" style="position:absolute;inset:0;background:black"></a>
            <span role="img" style="pointer-events:none" aria-label="stars CANARY_COVERED"></span>
        </article>
        <article style="position:relative">
            <article><a href="/other" style="position:absolute;inset:0"></a></article>
            <span role="img" style="pointer-events:none" aria-label="stars CANARY_NEIGHBOR"></span>
        </article>
        <span id="long" role="img"></span>
        <script>
            host.attachShadow({mode:'open'}).innerHTML = '<section aria-hidden="true"><slot></slot></section>';
            masked.attachShadow({mode:'open'}).innerHTML = '<div style="filter:opacity(0)"><slot></slot></div>';
            document.getElementById('long').setAttribute('aria-label', 'stars CANARY_LONG'.repeat(100));
        </script>"#,
    );
    let adapter = Adapter::priorities(vec!["Wait"]);
    let mut client = adapter.client();
    let mut request = page.request("Read the listing.", json!({}));
    request["checks"] = json!([]);
    request["find"] = json!("stars");
    let result = run(&mut client, request, &[]).result;
    let calls = adapter.decisions.lock().unwrap();
    assert_eq!(calls.len(), 2, "{result}");
    assert_eq!(
        calls[1]["request"]["state"]["page"]["find"]["matches"],
        json!([])
    );
    assert!(!calls.iter().any(|call| call.to_string().contains("CANARY")));
    assert!(!result.to_string().contains("CANARY"));
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn viewport_icons_do_not_reuse_a_sibling_card_caption() {
    let page = Page::new(
        r#"<!doctype html><article>
        <div><p>A</p><div>Store A</div></div>
        <div><p><span role="img" aria-label="4 stars" style="display:inline-block;width:94px;height:20px"></span></p><div>Store B</div></div>
        </article>"#,
    );
    let adapter = Adapter::priorities(vec!["Wait"]);
    let mut client = adapter.client();
    let mut request = page.request("Read the listing.", json!({}));
    request["checks"] = json!([]);
    request["find"] = json!("stars");
    let result = run(&mut client, request, &[]).result;
    let calls = adapter.decisions.lock().unwrap();
    assert_eq!(calls.len(), 2, "{result}");
    assert_eq!(
        calls[1]["request"]["state"]["page"]["find"]["matches"][0]["text"],
        "4 stars"
    );
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn viewport_icons_spend_the_shared_layout_probe_budget() {
    let page = Page::new(
        r#"<!doctype html><style>
        article {position:relative}
        span {position:absolute;width:94px;height:20px;pointer-events:none}
        a {position:absolute;width:94px;height:20px;z-index:1}
        </style><p>Catalog</p><article><a href="/a"><span></span></a></article>
        <script>document.querySelector('article').insertAdjacentHTML('beforeend',
          '<span role="img" aria-label="stars"></span>'.repeat(2050));</script>"#,
    );
    let adapter = Adapter::priorities(vec!["Wait"]);
    let mut client = adapter.client();
    let mut request = page.request("Read the listing.", json!({}));
    request["checks"] = json!([]);
    request["find"] = json!("stars");
    let result = run(&mut client, request, &[]).result;
    let calls = adapter.decisions.lock().unwrap();
    assert_eq!(calls.len(), 2, "{result}");
    let find = &calls[1]["request"]["state"]["page"]["find"];
    assert_eq!(find["coverage"], "partial", "{find}");
    assert_eq!(find["matches"], json!([]));
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn viewport_icon_budget_is_independent_of_obscured_label_contents() {
    let observe = |label: &str| {
        listing_matches(&format!(
            r#"<!doctype html><style>
            span {{display:inline-block;width:94px;height:20px}}
            #masked span {{position:absolute;left:180px;top:10px;filter:opacity(0)}}
            </style>
            <div id="masked"></div>
            <script>document.getElementById('masked').innerHTML =
              '<span role="img" aria-label="{label}"></span>'.repeat(2049)</script>
            <article>Visible<span role="img" aria-label="5 stars"></span></article>"#
        ))
    };
    assert_eq!(observe("3 stars"), observe("other"));
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn viewport_icons_respect_blocked_literals_before_provider_dispatch() {
    check_icon_privacy("");
    check_icon_privacy(r#"<article>Cafe<span role="img" aria-label="4 stars"></span></article>"#);
}

fn check_icon_privacy(prefix: &str) {
    let page = Page::new(&format!(
        r#"<!doctype html><style>span{{display:inline-block;width:94px;height:20px}}</style>
        {prefix}<article>Library<span role="img" aria-label="Private stars"></span></article>"#
    ));
    let adapter = Adapter::priorities(vec!["Wait"]);
    let mut client = adapter.client();
    let mut request = page.request("Read the listing.", json!({}));
    request["checks"] = json!([]);
    request["find"] = json!("stars");
    request["privacy"] = json!({"blocked_literals":["Private stars"]});
    let result = run(&mut client, request, &[]).result;
    assert_eq!(result["reason"], "privacy_blocked", "{result}");
    assert_eq!(adapter.decisions.lock().unwrap().len(), 1);
    assert!(!result.to_string().contains("Private stars"));
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn find_suppresses_icons_projected_through_closed_slots() {
    let page = Page::new(
        r#"<!doctype html><p>Library</p>
        <div id="host"><span role="img" style="display:inline-block;width:94px;height:20px"
            aria-label="CANARY stars"></span></div>
        <script>host.attachShadow({mode:'closed'}).innerHTML = '<section aria-hidden="true"><slot></slot></section>';</script>"#,
    );
    let adapter = Adapter::priorities(vec!["Wait"]);
    let mut client = adapter.client();
    let mut request = page.request("Read the listing.", json!({}));
    request["checks"] = json!([]);
    request["find"] = json!("stars");
    let result = run(&mut client, request, &[]).result;
    let calls = adapter.decisions.lock().unwrap();
    assert_eq!(calls.len(), 2, "{result}");
    assert!(calls[1]["request"]["state"]["page"].get("find").is_none());
    assert!(!calls.iter().any(|call| call.to_string().contains("CANARY")));
    assert!(!result.to_string().contains("CANARY"));
}

#[test]
#[ignore = "requires installed sandboxed Chrome"]
fn find_rechecks_icon_label_before_dispatch() {
    recheck_icon("", 0);
    recheck_icon(
        r#"<article>Cafe<span role="img" style="display:inline-block;width:94px;height:20px" aria-label="5 stars"></span></article>"#,
        1,
    );
}

fn recheck_icon(prefix: &str, index: usize) {
    let page = Page::new(&[
        r#"<!doctype html>
        <label><input type="checkbox" id="first">First</label>
        <label><input type="checkbox" id="second">Second</label>
        <p id="status">Pending</p>"#,
        prefix,
        r#"<article>Library <span id="rating" role="img" style="display:inline-block;width:94px;height:20px" aria-label="4 stars"></span></article>
        <script>
            document.addEventListener('change', e => {
                document.querySelector('#status').textContent = 'Complete';
                fetch('/event', {method:'POST',body:JSON.stringify(e.target.id)});
            });
        </script>"#,
    ].concat());
    let temporary = std::env::temp_dir().join(format!("find-icons-{}", std::process::id()));
    std::fs::create_dir(&temporary).unwrap();
    let profile = temporary.clone();
    let url = format!("{}/", page.server.url);
    let mut call = 0;
    let adapter = Adapter::with_request(move |request, options| {
        call += 1;
        let text = &request["state"]["page"]["find"]["matches"][index]["text"];
        let prefix = match call {
            1 => "Wait",
            2 => {
                assert_eq!(text, "Library — 4 stars");
                evaluate_owned_chrome(
                    &profile,
                    &url,
                    "document.querySelector('#rating').setAttribute('aria-label', '3 stars'); true",
                );
                "Check \"First\""
            }
            3 => {
                assert_eq!(text, "Library — 3 stars");
                "Check \"Second\""
            }
            _ => panic!("unexpected call {call}"),
        };
        options
            .iter()
            .position(|(_, label)| label.starts_with(prefix))
            .unwrap()
    });
    let mut client = adapter.client_with_tmpdir(Some(&temporary));
    let mut request = page.request("Choose First for four stars, otherwise Second.", json!({}));
    request["find"] = json!("stars");
    let observed = run(&mut client, request, &[]);
    assert_verified(&mut client, &observed);
    assert_eq!(adapter.decisions.lock().unwrap().len(), 3);
    assert_eq!(*page.events.lock().unwrap(), [json!("second")]);
    drop(client);
    std::fs::remove_dir_all(temporary).unwrap();
}
