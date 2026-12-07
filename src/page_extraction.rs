use crate::browser::BrowserResult;
use reqwest::Url;
use serde_json::{Value, json};

fn malformed<T>() -> BrowserResult<T> {
    Err("observation_failed".into())
}

fn exact_keys(value: &Value, keys: &[&str]) -> bool {
    value.as_object().is_some_and(|object| {
        object.len() == keys.len() && keys.iter().all(|key| object.contains_key(*key))
    })
}

fn public_url(mut url: Url) -> Option<String> {
    if !matches!(url.scheme(), "http" | "https") || url.host().is_none() || url.port() == Some(0) {
        return None;
    }
    url.set_username("").ok()?;
    url.set_password(None).ok()?;
    url.set_query(None);
    url.set_fragment(None);
    Some(url.into())
}

fn normalized_data(raw: &Value, mode: &str, document: &Url) -> BrowserResult<Value> {
    match mode {
        "main" | "text" => {
            if !exact_keys(raw, &["text"]) || !raw["text"].is_string() {
                return malformed();
            }
            Ok(raw.clone())
        }
        "links" => {
            if !exact_keys(raw, &["links"]) {
                return malformed();
            }
            let Some(links) = raw["links"].as_array() else {
                return malformed();
            };
            let mut output = Vec::with_capacity(links.len());
            for link in links {
                if !exact_keys(link, &["text", "href"]) {
                    return malformed();
                }
                let (Some(text), Some(href)) = (link["text"].as_str(), link["href"].as_str())
                else {
                    return malformed();
                };
                if let Some(url) = document.join(href).ok().and_then(public_url) {
                    output.push(json!({"text":text,"href":url}));
                }
            }
            Ok(json!({"links":output}))
        }
        "tables" => {
            if !exact_keys(raw, &["tables"]) {
                return malformed();
            }
            let Some(tables) = raw["tables"].as_array() else {
                return malformed();
            };
            for table in tables {
                if !exact_keys(table, &["rows"]) {
                    return malformed();
                }
                let Some(rows) = table["rows"].as_array() else {
                    return malformed();
                };
                for row in rows {
                    if !exact_keys(row, &["cells"]) {
                        return malformed();
                    }
                    let Some(cells) = row["cells"].as_array() else {
                        return malformed();
                    };
                    for cell in cells {
                        if !exact_keys(cell, &["text", "header", "row_span", "col_span"])
                            || !cell["text"].is_string()
                            || !cell["header"].is_boolean()
                            || cell["row_span"].as_u64().is_none_or(|span| span == 0)
                            || cell["col_span"].as_u64().is_none_or(|span| span == 0)
                        {
                            return malformed();
                        }
                    }
                }
            }
            Ok(raw.clone())
        }
        _ => malformed(),
    }
}

fn empty_data(mode: &str) -> Value {
    match mode {
        "main" | "text" => json!({"text":""}),
        "links" => json!({"links":[]}),
        _ => json!({"tables":[]}),
    }
}

fn escaped_char_bytes(character: char) -> usize {
    match character {
        '"' | '\\' | '\u{08}' | '\t' | '\n' | '\u{0c}' | '\r' => 2,
        '\u{00}'..='\u{1f}' => 6,
        _ => character.len_utf8(),
    }
}

fn text_prefix(text: &str, budget: usize) -> &str {
    let mut used = 0;
    let mut end = 0;
    for (offset, character) in text.char_indices() {
        let size = escaped_char_bytes(character);
        if size > budget.saturating_sub(used) {
            break;
        }
        used += size;
        end = offset + character.len_utf8();
    }
    &text[..end]
}

fn collection_prefix(items: &[Value], remaining: usize) -> BrowserResult<Vec<Value>> {
    let mut used = 0;
    let mut output = Vec::new();
    for item in items {
        let size = serde_json::to_vec(item)?.len() + usize::from(!output.is_empty());
        if size > remaining.saturating_sub(used) {
            break;
        }
        used += size;
        output.push(item.clone());
    }
    Ok(output)
}

fn table_prefix(tables: &[Value], remaining: usize) -> BrowserResult<Vec<Value>> {
    let empty_table_bytes = serde_json::to_vec(&json!({"rows":[]}))?.len();
    let mut used = 0;
    let mut output = Vec::new();
    for table in tables {
        let overhead = empty_table_bytes + usize::from(!output.is_empty());
        if overhead > remaining.saturating_sub(used) {
            break;
        }
        let mut rows = Vec::new();
        let mut table_bytes = overhead;
        let mut has_cells = false;
        for row in table["rows"].as_array().unwrap() {
            let row_bytes = serde_json::to_vec(row)?.len() + usize::from(!rows.is_empty());
            if row_bytes > remaining.saturating_sub(used + table_bytes) {
                // Do not publish an empty shell when its first content row
                // cannot fit. The first omitted row ends the global prefix.
                if has_cells || (row["cells"].as_array().unwrap().is_empty() && !rows.is_empty()) {
                    output.push(json!({"rows":rows}));
                }
                return Ok(output);
            }
            has_cells |= !row["cells"].as_array().unwrap().is_empty();
            table_bytes += row_bytes;
            rows.push(row.clone());
        }
        used += table_bytes;
        output.push(json!({"rows":rows}));
    }
    Ok(output)
}

/// Build a bounded public artifact after the caller checks raw-field privacy.
pub(crate) fn encode(raw: &Value, mode: &str, max_bytes: usize) -> BrowserResult<Vec<u8>> {
    if !exact_keys(
        raw,
        &["url", "title", "source", "node_limit_reached", "data"],
    ) {
        return malformed();
    }
    let (Some(url), Some(title), Some(source), Some(node_limit)) = (
        raw["url"].as_str(),
        raw["title"].as_str(),
        raw["source"].as_str(),
        raw["node_limit_reached"].as_bool(),
    ) else {
        return malformed();
    };
    if (mode == "main" && !matches!(source, "main" | "article" | "body" | "none"))
        || (mode != "main" && source != "document")
    {
        return malformed();
    }
    let document = Url::parse(url).map_err(|_| "observation_failed")?;
    let exported_url = public_url(document.clone()).ok_or("observation_failed")?;
    let data = normalized_data(&raw["data"], mode, &document)?;
    let mut reasons = Vec::new();
    if node_limit {
        reasons.push("max_nodes");
    }
    let mut artifact = json!({
        "version":1,"kind":"page_extract","mode":mode,"url":exported_url,
        "title":title,"source":source,"truncated":node_limit,
        "truncation_reasons":reasons,"data":data
    });
    let full = serde_json::to_vec(&artifact)?;
    if full.len() <= max_bytes {
        return Ok(full);
    }

    let original = artifact["data"].take();
    artifact["data"] = empty_data(mode);
    artifact["truncated"] = json!(true);
    artifact["truncation_reasons"] = if node_limit {
        json!(["max_bytes", "max_nodes"])
    } else {
        json!(["max_bytes"])
    };
    let empty_size = serde_json::to_vec(&artifact)?.len();
    let remaining = max_bytes.checked_sub(empty_size).ok_or("storage_limit")?;
    artifact["data"] = match mode {
        "main" | "text" => {
            json!({"text":text_prefix(original["text"].as_str().unwrap(), remaining)})
        }
        "links" => {
            json!({"links":collection_prefix(original["links"].as_array().unwrap(), remaining)?})
        }
        "tables" => {
            json!({"tables":table_prefix(original["tables"].as_array().unwrap(), remaining)?})
        }
        _ => return malformed(),
    };
    let encoded = serde_json::to_vec(&artifact)?;
    if encoded.len() > max_bytes {
        return Err("storage_limit".into());
    }
    Ok(encoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(mode: &str, data: Value) -> Value {
        json!({"url":"https://example.test/read","title":"Title",
            "source":if mode == "main" {"main"} else {"document"},
            "node_limit_reached":false,"data":data})
    }

    fn decoded(raw: &Value, mode: &str, budget: usize) -> Value {
        serde_json::from_slice(&encode(raw, mode, budget).unwrap()).unwrap()
    }

    #[test]
    fn preserves_complete_artifact_and_empty_data_for_every_mode() {
        for (mode, data) in [
            ("main", json!({"text":"А Б\nВ\nГ\nНижний абзац"})),
            ("text", json!({"text":""})),
            ("links", json!({"links":[]})),
            ("tables", json!({"tables":[{"rows":[]}]})),
        ] {
            let result = decoded(&raw(mode, data.clone()), mode, 64_000);
            assert_eq!(result["data"], data);
            assert_eq!(result["version"], 1);
            assert_eq!(result["kind"], "page_extract");
            assert_eq!(result["truncated"], false);
            assert_eq!(result["truncation_reasons"], json!([]));
            assert_eq!(result.as_object().unwrap().len(), 9);
        }
    }

    #[test]
    fn sanitizes_urls_preserves_duplicate_links_and_skips_other_schemes() {
        let mut input = raw(
            "links",
            json!({"links":[
                {"text":"А","href":"/a?q=secret#part"},
                {"text":"А","href":"/a?q=secret#part"},
                {"text":"","href":""},
                {"text":"Credentials","href":"https://user:pass@other.test/keep?q=secret#part"},
                {"text":"Script","href":"javascript:void(0)"},
                {"text":"Mail","href":"mailto:example@example.test"}
            ]}),
        );
        input["url"] = json!("https://reader:password@example.test/read?q=secret#part");
        let result = decoded(&input, "links", 64_000);
        assert_eq!(result["url"], "https://example.test/read");
        assert_eq!(
            result["data"]["links"],
            json!([
                {"text":"А","href":"https://example.test/a"},
                {"text":"А","href":"https://example.test/a"},
                {"text":"","href":"https://example.test/read"},
                {"text":"Credentials","href":"https://other.test/keep"}
            ])
        );
    }

    #[test]
    fn text_truncates_at_unicode_scalars_and_counts_json_escapes() {
        let text = "А😀\"\\\n\r\u{00}\u{07}\u{08}\u{0c}\tБ".repeat(12);
        let input = raw("text", json!({"text":text}));
        let full_size = encode(&input, "text", 64_000).unwrap().len();
        for budget in 0..=full_size {
            let result = encode(&input, "text", budget);
            match result {
                Ok(bytes) => {
                    assert!(bytes.len() <= budget);
                    let artifact: Value = serde_json::from_slice(&bytes).unwrap();
                    let prefix = artifact["data"]["text"].as_str().unwrap();
                    assert!(text.starts_with(prefix));
                    if artifact["truncated"] == true {
                        assert_eq!(artifact["truncation_reasons"], json!(["max_bytes"]));
                        if let Some(next) = text[prefix.len()..].chars().next() {
                            assert!(bytes.len() + escaped_char_bytes(next) > budget);
                        }
                    }
                }
                Err(error) => assert_eq!(error.to_string(), "storage_limit"),
            }
        }
    }

    #[test]
    fn links_use_only_whole_prefix_records() {
        let links = json!([
            {"text":"First","href":"/first"},
            {"text":"Very long second","href":format!("/{}", "x".repeat(400))},
            {"text":"Third","href":"/third"}
        ]);
        let input = raw("links", json!({"links":links}));
        let full = encode(&input, "links", 64_000).unwrap().len();
        let mut found_one = false;
        for budget in 0..full {
            if let Ok(bytes) = encode(&input, "links", budget) {
                assert!(bytes.len() <= budget);
                let artifact: Value = serde_json::from_slice(&bytes).unwrap();
                let output = artifact["data"]["links"].as_array().unwrap();
                if output.len() == 1 {
                    found_one = true;
                    assert_eq!(output[0]["text"], "First");
                }
                assert!(output.len() < 3);
            }
        }
        assert!(found_one);
    }

    fn row(text: &str) -> Value {
        json!({"cells":[{"text":text,"header":false,"row_span":2,"col_span":1}]})
    }

    #[test]
    fn tables_keep_whole_rows_and_do_not_publish_an_unfitting_first_row() {
        let input = raw(
            "tables",
            json!({"tables":[
                {"rows":[row("A"), row(&"wide".repeat(70)), row("C")]},
                {"rows":[row("D")]}
            ]}),
        );
        let full = encode(&input, "tables", 64_000).unwrap().len();
        let mut found_one = false;
        for budget in 0..full {
            if let Ok(bytes) = encode(&input, "tables", budget) {
                assert!(bytes.len() <= budget);
                let artifact: Value = serde_json::from_slice(&bytes).unwrap();
                let tables = artifact["data"]["tables"].as_array().unwrap();
                if let Some(table) = tables.first() {
                    assert!(!table["rows"].as_array().unwrap().is_empty());
                    if table["rows"].as_array().unwrap().len() == 1 {
                        found_one = true;
                        assert_eq!(table["rows"][0], row("A"));
                        assert_eq!(tables.len(), 1);
                    }
                }
            }
        }
        assert!(found_one);
    }

    #[test]
    fn metadata_budget_is_exact_and_reasons_have_stable_order() {
        let mut input = raw("main", json!({"text":"x".repeat(1000)}));
        input["node_limit_reached"] = json!(true);
        input["title"] = json!("Long immutable title".repeat(30));
        let limited = decoded(&input, "main", 1000);
        assert_eq!(limited["title"], input["title"]);
        assert_eq!(
            limited["truncation_reasons"],
            json!(["max_bytes", "max_nodes"])
        );
        assert_eq!(
            encode(&input, "main", 64).unwrap_err().to_string(),
            "storage_limit"
        );
        let complete = decoded(&input, "main", 64_000);
        assert_eq!(complete["truncation_reasons"], json!(["max_nodes"]));
    }

    #[test]
    fn tables_retain_completed_tables_and_drop_an_unfitting_first_content_row() {
        let empty = json!({"rows":[]});
        let prefix = json!({"rows":[{"cells":[]} ]});
        let input = raw(
            "tables",
            json!({"tables":[
                empty,
                {"rows":[{"cells":[]}, row(&"wide".repeat(200))]},
                prefix
            ]}),
        );
        let mut expected = decoded(&input, "tables", 64_000);
        expected["data"] = json!({"tables":[empty]});
        expected["truncated"] = json!(true);
        expected["truncation_reasons"] = json!(["max_bytes"]);
        let budget = serde_json::to_vec(&expected).unwrap().len() + 40;
        assert_eq!(decoded(&input, "tables", budget), expected);
    }

    #[test]
    fn table_cells_and_spans_are_preserved_without_expanding_a_grid() {
        let tables = json!([{"rows":[
            {"cells":[{"text":"H","header":true,"row_span":1,"col_span":2}]},
            {"cells":[{"text":"A","header":false,"row_span":2,"col_span":1},
                      {"text":"B","header":false,"row_span":1,"col_span":1}]},
            {"cells":[{"text":"C","header":false,"row_span":1,"col_span":1}]}
        ]}]);
        let result = decoded(&raw("tables", json!({"tables":tables})), "tables", 64_000);
        assert_eq!(result["data"]["tables"], tables);
    }

    #[test]
    fn rejects_malformed_data_even_after_an_unfitting_prefix() {
        for (mode, input) in [
            ("invalid", raw("invalid", json!({"text":""}))),
            ("text", raw("text", json!({"text":1}))),
            ("text", raw("text", json!({"text":"", "extra":true}))),
            (
                "links",
                raw("links", json!({"links":[{"text":"A", "href":3}]})),
            ),
            (
                "tables",
                raw(
                    "tables",
                    json!({"tables":[{"rows":[{"cells":[
                        {"text":"A", "header":false,"row_span":0,"col_span":1}
                    ]}]}]}),
                ),
            ),
            (
                "tables",
                raw(
                    "tables",
                    json!({"tables":[{"rows":[row(&"a".repeat(1000)),
                        {"cells":[{"text":"B","header":"false","row_span":1,"col_span":1}]}
                    ]}]}),
                ),
            ),
        ] {
            assert_eq!(
                encode(&input, mode, 1).unwrap_err().to_string(),
                "observation_failed"
            );
        }
    }
}
