use super::*;
use crate::task_runner::{actions, preparation::Preparation};
use serde_json::json;

fn fields(n: usize) -> (Value, Value) {
    let mut values = json!({});
    let mut choices = Vec::new();
    let effect = json!({"destination":["https://example.org/save","post",""],"sensitiveForm":false,"oversized":false,"formState":[]});
    for i in 0..n {
        let name = format!("Field {i}");
        values[&name] = json!(format!("privateMarker{i}"));
        choices.push(json!({"label":name,"id":format!("f{i}"),"operation":"fill","tag":"INPUT","inputType":"text","current":"","formOwner":1,"nativeFormId":2,"effect":effect,"nativeInvalid":true,"missingRequiredValue":true}));
    }
    choices.push(json!({"label":"Save","id":"save","tag":"BUTTON","inputType":"submit","operation":"click","formOwner":1,"nativeFormId":2,"effect":effect,"validatingSubmit":true}));
    (
        json!({"url":"https://example.org/","choices":choices,"oversized":false,"textTruncated":false,"depthTruncated":false}),
        values,
    )
}

fn candidate(page: &Value, values: &Value, goal: &str) -> Option<Batch> {
    Batch::offer(
        BatchMode::Mixed,
        goal,
        page,
        values.as_object()?,
        &actions(page, values, false).unwrap(),
    )
}

#[test]
fn bounded_choice_preserves_the_ordinary_menu_and_hides_values() {
    for n in [0, 1, 2, 3, 5, 6, 10] {
        let (page, values) = fields(n);
        let batch = candidate(&page, &values, "Save");
        if n < 2 {
            assert!(batch.is_none());
            continue;
        }
        let batch = batch.unwrap();
        assert_eq!(batch.targets.len(), n.min(MAX_EDITS));
        assert_eq!(batch.submit, "save");
        assert!(!batch.label.contains("privateMarker"));
        assert!(!batch.label.contains("Field 5"));
        let mut menu = actions(&page, &values, false).unwrap();
        assert_eq!(
            menu.iter()
                .filter(|a| a.preparation_label.is_some())
                .count(),
            1
        );
        assert!(
            batch
                .next(&page, &menu, 0)
                .unwrap()
                .preparation_label
                .is_none()
        );
        menu.retain(|a| a.preparation_label.is_none());
        assert!(batch.next(&page, &menu, 0).is_none());
        assert!(
            Batch::offer(
                BatchMode::Fields,
                "Save",
                &page,
                values.as_object().unwrap(),
                &menu
            )
            .is_none()
        );
    }
}

#[test]
fn validates_every_prefix_and_does_not_rebind_changed_neighbours() {
    let (mut page, values) = fields(3);
    page["choices"][1]["tag"] = json!("TEXTAREA");
    page["choices"][1]["inputType"] = json!("textarea");
    let batch = candidate(&page, &values, "Save").unwrap();
    for i in 0..3 {
        let menu = actions(&page, &values, false).unwrap();
        let edit = batch.next(&page, &menu, i).unwrap();
        assert_eq!(edit.target, format!("f{i}"));
        assert!(!batch.matches(&page, i + 1));
        page["choices"][i]["current"] = json!(edit.value);
        for key in ["nativeInvalid", "missingRequiredValue"] {
            page["choices"][i].as_object_mut().unwrap().remove(key);
        }
        for c in page["choices"].as_array_mut().unwrap() {
            c["formOwner"] = json!(42);
        }
        assert!(batch.matches(&page, i + 1));
        for path in [
            "/choices/0/current",
            "/choices/1/id",
            "/choices/2/nativeFormId",
            "/choices/3/label",
            "/choices/3/effect/destination/0",
            "/url",
        ] {
            let mut changed = page.clone();
            *changed.pointer_mut(path).unwrap() = json!("changed");
            assert!(!batch.matches(&changed, i + 1), "{path}");
        }
    }
    assert!(
        batch
            .next(&page, &actions(&page, &values, false).unwrap(), 3)
            .is_none()
    );
}

#[test]
fn rejects_ambiguity_unsafe_fields_and_incomplete_snapshots() {
    let (page, values) = fields(3);
    for (path, value) in [
        ("/textTruncated", json!(true)),
        ("/depthTruncated", json!(true)),
        ("/oversized", json!(true)),
        ("/choices/0/id", json!("f1")),
        ("/choices/0/label", json!("Field 1")),
        ("/choices/0/inputType", json!("password")),
        ("/choices/0/inputType", json!("file")),
        ("/choices/0/nativeFormId", json!(3)),
        ("/choices/0/effect/sensitiveForm", json!(true)),
        (
            "/choices/0/effect/destination/0",
            json!("https://other.test/"),
        ),
        ("/choices/3/validatingSubmit", json!(false)),
        ("/choices/3/label", json!("Purchase")),
    ] {
        let mut invalid = page.clone();
        *invalid.pointer_mut(path).unwrap() = value;
        assert!(candidate(&invalid, &values, "Save").is_none(), "{path}");
    }
    for key in ["readonly", "disabled", "editable"] {
        let mut invalid = page.clone();
        invalid["choices"][0][key] = json!(true);
        assert!(candidate(&invalid, &values, "Save").is_none());
    }
    let mut duplicate = page.clone();
    duplicate["choices"][1]["aliases"] = json!(["Field 0"]);
    assert!(candidate(&duplicate, &values, "Save").is_none());
    let mut missing = page.clone();
    missing["choices"][0]["effect"]["download"] = json!(true);
    assert!(candidate(&missing, &values, "Save").is_none());
}

#[test]
fn filters_match_exact_states_and_preserve_existing_selection() {
    let (mut page, _) = fields(3);
    let effect = page["choices"][0]["effect"].clone();
    for (i, name) in ["In stock", "Pickup"].into_iter().enumerate() {
        page["choices"][i] = json!({"id":format!("f{i}"),"label":name,"operation":"click","tag":"INPUT","inputType":"checkbox","current":"false","formOwner":1,"nativeFormId":2,"effect":effect});
    }
    page["choices"][2] = json!({"id":"f2","label":"Delivery","operation":"select","tag":"SELECT","current":"s","formOwner":1,"nativeFormId":2,"effect":effect,
    "options":[{"label":"Slow","value":"s","disabled":false},{"label":"Express","value":"e","disabled":false}]});
    let goal = "Set filters: Delivery=Express, In stock=on, Pickup=off";
    let values = json!({});
    let group = candidate(&page, &values, goal).unwrap();
    assert_eq!(group.targets, ["f0", "f2"]);
    assert_eq!(
        group.label,
        r#"Batch 2 without submitting: Check "In stock"; Select "Express" for "Delivery""#
    );
    assert!(
        Batch::offer(
            BatchMode::Fields,
            goal,
            &page,
            values.as_object().unwrap(),
            &actions(&page, &values, false).unwrap()
        )
        .is_none()
    );
    for invalid in [
        "Delivery=Express, In stock=on, In stock=off",
        "Delivery=Express, In stock=on and submit",
        "In stock=on, Delivery=on",
        "In stock=on, Pickup=on, Missing=off",
        "Delivery=Express, In stock=on, Unknown=x",
    ] {
        assert!(candidate(&page, &values, &format!("Set filters: {invalid}")).is_none());
    }
    for (path, value) in [
        ("/choices/2/options/0/label", json!("Express")),
        ("/choices/2/options/0/value", json!("e")),
        ("/choices/2/options/1/disabled", json!(true)),
    ] {
        let mut bad = page.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(candidate(&bad, &values, goal).is_none());
    }
    let mut ambiguous = page.clone();
    ambiguous["choices"][2]["options"]
        .as_array_mut()
        .unwrap()
        .push(json!({"value":"other","label":"Other","disabled":false}));
    assert!(candidate(&ambiguous, &values, goal).is_none());
    page["choices"][0]["current"] = json!("true");
    assert_eq!(
        group
            .next(&page, &actions(&page, &values, false).unwrap(), 1)
            .unwrap()
            .value
            .as_deref(),
        Some("e")
    );
    page["choices"][2]["current"] = json!("e");
    assert!(group.matches(&page, 2));
    page["choices"][1]["current"] = json!("true");
    assert!(!group.matches(&page, 2));
}

#[test]
fn preparation_stays_in_control_of_recognized_goals() {
    let values = json!({"Subject":"rings","Origin":"London"});
    let map = values.as_object().unwrap();
    assert!(Preparation::new("Fill the required fields and save", map).allows_batch());
    assert!(!Preparation::new("Search for rings and search from London.", map).allows_batch());
}

#[test]
fn aliases_and_supplied_suffix_must_match_uniquely() {
    let (mut page, mut values) = fields(2);
    page["choices"][0]["aliases"] = json!(["f0", "Field 0"]);
    values["f0"] = json!("conflicting value");
    assert!(candidate(&page, &values, "Save").is_none());
    values.as_object_mut().unwrap().remove("Field 0");
    let goal = format!("Save\n\nProvided field values: {values}");
    assert!(candidate(&page, &values, &goal).is_some());
    values["f0"] = json!("different");
    assert!(candidate(&page, &values, &goal).is_none());
    values["f0"] = json!("");
    assert!(candidate(&page, &values, "Save").is_none());
    let duplicate = page["choices"][2].clone();
    page["choices"].as_array_mut().unwrap().push(duplicate);
    page["choices"][3]["id"] = json!("submit2");
    values["f0"] = json!("value");
    assert!(candidate(&page, &values, "Save").is_none());
}
