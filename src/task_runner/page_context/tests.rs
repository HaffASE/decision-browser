use super::*;
use crate::task_runner::{actions, base_labels};

fn page(n: usize, bytes: usize) -> Value {
    let mut choices = Vec::new();
    let mut lines = Vec::new();
    for i in 0..n {
        let mut label = format!("Статья 🦊 {i}");
        label.push_str(&"a".repeat(bytes / n + usize::from(i < bytes % n) - label.len()));
        let href = format!("https://example.org/path/{i}");
        choices.push(json!({"id":format!("id{i}"),"operation":"click","tag":"A","label":label,
            "role":"","editable":false,"href":href,
            "effect":{"href":href,"download":false,"formState":[],"formContext":"","sensitiveForm":false,
                      "signals":[label],"linkTarget":"","oversized":false}}));
        lines.push(label);
    }
    lines.push("Item 42\n$11\n12 results".into());
    json!({"url":"https://example.org/","text":lines.join("\n"),"choices":choices,
           "scroll":{"x":0,"y":0},"textTruncated":false,"depthTruncated":false,"oversized":false})
}

fn candidate(p: &Value) -> Option<Prefix> {
    let offered = actions(p, &json!({}), false).unwrap();
    prefix(p, &offered, &base_labels(&offered, false))
}

#[test]
fn exact_bounds_are_inclusive_and_count_utf8_without_separators() {
    for (n, bytes, ok) in [
        (4, 250, false),
        (5, 249, false),
        (5, 250, true),
        (32, 4096, true),
        (33, 4096, false),
        (32, 4097, false),
    ] {
        assert_eq!(candidate(&page(n, bytes)).is_some(), ok, "{n} {bytes}");
    }
    for (a, b, pass) in [
        (4000, 3873, false),
        (4000, 3872, true),
        (5000, 4850, true),
        (5000, 4851, false),
        (1, 2, false),
    ] {
        assert_eq!(worthwhile(a, b), pass);
    }
}

#[test]
fn reject_ambiguous_incomplete_or_non_navigation_pages() {
    for (pointer, bad) in [
        ("/choices/2/id", json!("id1")),
        ("/choices/2/tag", json!("BUTTON")),
        ("/choices/1/effect/linkTarget", json!("_blank")),
        ("/choices/3/effect/download", json!(true)),
        ("/choices/3/effect/formState", json!([1])),
        ("/choices/2/role", json!("tab")),
        ("/choices/3/effect/signals", json!(["Buy"])),
        ("/choices/5/label", json!("Buy")),
        ("/choices/4/editable", json!(true)),
        ("/choices/2/effect/href", json!("https://elsewhere.org/")),
        ("/scroll/y", Value::Null),
        ("/textTruncated", json!(true)),
        ("/depthTruncated", json!(true)),
        ("/oversized", json!(true)),
    ] {
        let mut p = page(6, 360);
        *p.pointer_mut(pointer).unwrap() = bad;
        assert!(candidate(&p).is_none(), "{pointer}");
    }
    let mut p = page(6, 360);
    let original = p["text"].as_str().unwrap().to_owned();
    for line in [
        p["choices"][3]["label"].as_str().unwrap().to_owned(),
        "[First 5 lines match the labels of the first 5 actions, in order]".into(),
    ] {
        p["text"] = json!(format!("{original}\n{line}"));
        assert!(candidate(&p).is_none());
    }
    p["text"] = json!(original.split("\nItem").next().unwrap());
    assert!(candidate(&p).is_none());
    p["text"] = json!(original);
    let offered = actions(&p, &json!({}), false).unwrap();
    let mut labels = base_labels(&offered, false);
    labels[0].push('x');
    assert!(prefix(&p, &offered, &labels).is_none());
}

fn project(
    p: &Value,
    mode: Mode,
    previous: Option<Basis>,
    loader: &str,
    remaining: usize,
) -> Prepared {
    let offered = actions(p, &json!({}), false).unwrap();
    let labels = base_labels(&offered, false);
    let state =
        json!({"page":{"url":p["url"],"text":p["text"]},"earlier_page_observations":["untouched"]});
    prepare(
        mode,
        Some(Observation {
            snapshot: p,
            context: Some((2, loader)),
            offered: &offered,
            labels: &labels,
            blocked: &[],
        }),
        previous,
        state,
        remaining,
        |s| serde_json::to_vec(s).ok(),
    )
}

#[test]
fn branches_preserve_the_exact_budget_boundary_and_current_facts() {
    let p = page(12, 600);
    let previous = || {
        project(&p, Mode::B1, None, "first", usize::MAX)
            .basis
            .unwrap()
            .dispatched("wait", None)
    };
    let a = project(&p, Mode::A, None, "first", usize::MAX);
    assert!(a.measurement.is_none() && a.basis.is_none());
    let first = project(&p, Mode::B1, None, "first", usize::MAX);
    assert_eq!(first.state, a.state);
    assert_eq!(first.measurement.unwrap().reason, "no_match");
    let mut updated = p.clone();
    updated["text"] = json!(p["text"].as_str().unwrap().replace("$11", "$12"));
    let shadow = project(&updated, Mode::Shadow, previous(), "first", usize::MAX);
    assert_eq!(shadow.state["page"]["text"], updated["text"]);
    let receipt = shadow.measurement.unwrap();
    assert!(receipt.eligible());
    assert_eq!(receipt.selected(), receipt.baseline);
    let budget = receipt.baseline.len();
    let refused = project(&updated, Mode::B1, previous(), "first", budget - 1);
    assert_eq!(refused.state, shadow.state);
    assert!(refused.basis.is_none());
    for available in [budget, budget + 1] {
        let b = project(&updated, Mode::B1, previous(), "first", available);
        assert_eq!(
            b.state["page"]["text"],
            "[First 12 lines match the labels of the first 12 actions, in order]\nItem 42\n$12\n12 results"
        );
        assert_eq!(b.state["earlier_page_observations"], json!(["untouched"]));
        assert_eq!(
            b.measurement.unwrap().selected(),
            receipt.candidate.as_deref().unwrap()
        );
    }
}

#[test]
fn a_new_loader_requires_an_exact_ordinary_link_and_unchanged_prefix() {
    let p = page(10, 500);
    let current = || {
        project(&p, Mode::B1, None, "loader", usize::MAX)
            .basis
            .unwrap()
    };
    let next = |s: &Value, prior| {
        project(s, Mode::B1, prior, "new-loader", usize::MAX)
            .measurement
            .unwrap()
            .eligible()
    };
    let destination = "https://example.org/path/4";
    let click = || current().dispatched("click", Some(LinkWait::Navigation(destination)));
    assert!(current().dispatched("click", None).is_none());
    assert!(
        current()
            .dispatched("click", Some(LinkWait::Checked(destination)))
            .is_none()
    );
    assert!(current().dispatched("more_controls", None).is_none());
    assert!(!next(&p, current().dispatched("scroll", None)));
    assert!(!next(&p, click()));
    let mut target = p.clone();
    target["url"] = json!(destination);
    assert!(next(&target, click()));
    target["choices"][0]["href"] = json!("https://example.org/new");
    target["choices"][0]["effect"]["href"] = json!("https://example.org/new");
    assert!(!next(&target, click()));
    let mut target = p.clone();
    target["url"] = json!(destination);
    target["choices"].as_array_mut().unwrap().swap(0, 1);
    let mut lines: Vec<_> = target["text"].as_str().unwrap().split('\n').collect();
    lines.swap(0, 1);
    target["text"] = json!(lines.join("\n"));
    assert!(!next(&target, click()));
}

#[test]
fn reject_escaped_labels_and_duplicate_labels() {
    for replacement in ["quoted \"item\"", "escaped \\ item", "control\titem"] {
        let mut p = page(8, 480);
        let old = p["choices"][0]["label"].as_str().unwrap();
        p["text"] = json!(p["text"].as_str().unwrap().replace(old, replacement));
        p["choices"][0]["label"] = json!(replacement);
        assert!(candidate(&p).is_none());
    }
    let mut p = page(8, 480);
    p["choices"][7]["label"] = p["choices"][0]["label"].clone();
    assert!(candidate(&p).is_none());
}

#[test]
fn current_descriptions_alone_recover_verbatim_text() {
    let mut p = page(10, 500);
    let original_label = p["choices"][2]["label"].as_str().unwrap();
    let replacement = "🦊 Section; path /example";
    p["text"] = json!(format!(
        "{}\n\n  end  \n",
        p["text"]
            .as_str()
            .unwrap()
            .replace(original_label, replacement)
    ));
    p["choices"][2]["label"] = json!(replacement);
    p["choices"][1]["href"] = json!("https://example.org/#section");
    p["choices"][1]["effect"]["href"] = p["choices"][1]["href"].clone();
    let compact = candidate(&p).unwrap().replacement;
    let labels = base_labels(&actions(&p, &json!({}), false).unwrap(), false);
    let (marker, suffix) = compact.split_once('\n').unwrap();
    let count: usize = marker.split_whitespace().nth(1).unwrap().parse().unwrap();
    let mut restored = String::new();
    for label in &labels[..count] {
        let (text, caption) = label
            .strip_prefix("Click \"")
            .unwrap()
            .split_once('"')
            .unwrap();
        assert!(caption.starts_with("; path ") || caption == " on this page (fragment link)");
        restored.push_str(text);
        restored.push('\n');
    }
    restored.push_str(suffix);
    assert_eq!(restored, p["text"].as_str().unwrap());
}

#[test]
fn pagination_never_qualifies_even_with_a_visible_prefix() {
    use crate::{provider::Provider, task_runner::batch};
    for total in [26, 27, 255, 256] {
        let mut p = page(total - 3, (total - 3) * 50);
        let leading = p["text"]
            .as_str()
            .unwrap()
            .split('\n')
            .take(10)
            .collect::<Vec<_>>()
            .join("\n");
        p["text"] = json!(format!("{leading}\nCurrent page"));
        let all = actions(&p, &json!({}), false).unwrap();
        assert_eq!(all.len(), total);
        for provider in [Provider::Local, Provider::Luna] {
            let limit = provider.max_choices();
            for offset in [0, limit - 3] {
                let offered = batch(all.clone(), offset, limit);
                let labels = base_labels(&offered, false);
                assert_eq!(
                    offered.iter().any(|a| a.operation == "more_controls"),
                    total > limit
                );
                assert_eq!(prefix(&p, &offered, &labels).is_some(), total <= limit);
            }
        }
    }
}

#[test]
fn reveal_scroll_never_supplies_a_hidden_label_for_the_prefix() {
    let mut p = page(6, 360);
    let reveal = json!({"id":"scroll-e10","operation":"scroll","label":p["choices"][5]["label"]});
    p["choices"][5] = reveal;
    let compact = candidate(&p).unwrap().replacement;
    assert!(compact.starts_with("[First 5 lines "));
    assert!(compact.contains(p["choices"][5]["label"].as_str().unwrap()));
    p["choices"][5]["tag"] = json!("BUTTON");
    assert!(candidate(&p).is_none());
    p["choices"][5] = json!({"id":"hidden","operation":"scroll","label":"Hidden"});
    assert!(candidate(&p).is_none());
}
