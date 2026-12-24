//! Public MCP metadata plus strict request validation.
//!
//! The discovery document was captured from the PR #10 stdio server. Runtime
//! validation also applies model validators that JSON Schema cannot express.
use serde_json::{Value, json};
use std::sync::OnceLock;

const DEFINITIONS: &str = include_str!("../contracts/generated-tools.json");
pub(crate) const EXTRACT_DEFAULT_MAX_BYTES: u64 = 64_000;
pub(crate) const EXTRACT_MAX_BYTES: u64 = 1_000_000;

pub fn tools() -> Vec<Value> {
    definitions().to_vec()
}

fn tool_definition<'a>(definitions: &'a [Value], name: &str) -> Option<&'a Value> {
    definitions.iter().find(|tool| tool["name"] == name)
}

fn browser_run_defaults() -> [(&'static str, Value); 4] {
    [
        ("values", json!({})),
        ("checks", json!([])),
        ("limits", json!({})),
        ("privacy", json!({})),
    ]
}

fn definitions() -> &'static [Value] {
    static DEFINITIONS_CACHE: OnceLock<Vec<Value>> = OnceLock::new();
    DEFINITIONS_CACHE.get_or_init(|| {
        let mut definitions: Vec<Value> = serde_json::from_str(DEFINITIONS)
            .expect("checked-in MCP tool definitions must be valid JSON");
        let task = tool_definition(&definitions, "start_task")
            .expect("checked-in MCP definitions must include start_task");
        let mut input = task["inputSchema"]["$defs"]["TaskRequest"].clone();
        input["properties"]
            .as_object_mut()
            .unwrap()
            .remove("require_confirmation");
        input["required"] = json!(["goal", "start_url"]);
        input["title"] = json!("BrowserRunArguments");
        input["$defs"] = task["inputSchema"]["$defs"].clone();
        input["$defs"].as_object_mut().unwrap().remove("TaskRequest");
        input["properties"]["limits"]["description"] = json!("Execution and byte budgets; omitted or empty uses bounded defaults.");
        input["properties"]["privacy"]["description"] = json!("Local privacy controls; omitted or empty uses defaults with image sending disabled.");
        for (name, default) in browser_run_defaults() {
            input["properties"][name]["default"] = default;
        }
        definitions.push(json!({
            "name":"browser_run",
            "description":"Run one bounded browser goal with optional values, independent checks, limits and privacy controls. Returns the same task snapshot as start_task after cleanup, when human admission is needed, or after 60 seconds of waiting. A running snapshot keeps its original deadline and run_id; continue with get_task. A pending proposal uses present_admission and the same run. Server admission policy, origin restrictions and target revalidation apply. No checks means completed_unverified, never verified. If the response is lost, coordinate callers and recover with get_task without run_id. Never retry automatically, as another browser action may already have occurred. Use start_task with request.require_confirmation=true for an explicit scope form.",
            "annotations":task["annotations"],
            "inputSchema":input,
            "outputSchema":task["outputSchema"]
        }));
        let simple = definitions.last_mut().unwrap();
        let description = simple["description"].as_str().unwrap().to_owned();
        simple["description"] = json!(description + " Optional verification_goal selects version 2 completion evidence after checking capabilities.verification_v2. business requires a trusted host plan and independent data/history evidence. page and unspecified allow observation only. Cannot be combined with extract. Never remove verification_goal and retry after rejection or an unknown outcome.");
        definitions
    })
}

pub fn validate(name: &str, arguments: &Value) -> Result<(), &'static str> {
    let definitions = definitions();
    let definition = tool_definition(definitions, name).ok_or("unknown_tool")?;
    // The original request model trims goal before applying its length bounds.
    let mut normalized = arguments.clone();
    let goal_path = if name == "browser_run" {
        "/goal"
    } else {
        "/request/goal"
    };
    if matches!(name, "start_task" | "browser_run")
        && let Some(goal) = normalized.pointer_mut(goal_path)
        && let Some(text) = goal.as_str()
    {
        *goal = Value::String(text.trim().to_owned());
    }
    let schema = &definition["inputSchema"];
    if !matches_schema(&normalized, schema, schema) {
        return Err("invalid_arguments");
    }
    if name == "start_task"
        && (!valid_task(&normalized["request"])
            || normalized.get("idempotency_key").is_some()
                != normalized.get("server_instance_id").is_some())
    {
        return Err("invalid_arguments");
    }
    if name == "browser_run" && !valid_task(&browser_run_request(&normalized)) {
        return Err("invalid_arguments");
    }
    Ok(())
}

/// Expand optional convenience arguments only after their strict validation.
pub(crate) fn browser_run_request(arguments: &Value) -> Value {
    let mut request = arguments.clone();
    let fields = request
        .as_object_mut()
        .expect("validated browser_run arguments");
    for (name, default) in browser_run_defaults() {
        fields.entry(name).or_insert(default);
    }
    if let Some(goal) = request["goal"].as_str() {
        request["goal"] = json!(goal.trim());
    }
    request
}

pub(crate) fn task_digest(request: &Value) -> String {
    fn defaults(value: &mut Value, schema: &Value, root: &Value) {
        if let Some(reference) = schema["$ref"].as_str() {
            defaults(
                value,
                root.pointer(reference.strip_prefix('#').unwrap()).unwrap(),
                root,
            );
            return;
        }
        if let Some(fields) = value.as_object_mut() {
            if let Some(properties) = schema["properties"].as_object() {
                for (name, property) in properties {
                    if let Some(default) = property.get("default") {
                        fields
                            .entry(name.clone())
                            .or_insert_with(|| default.clone());
                    }
                    if let Some(value) = fields.get_mut(name) {
                        defaults(value, property, root);
                    }
                }
            }
        } else if let Some(items) = value.as_array_mut() {
            for item in items {
                defaults(item, &schema["items"], root);
            }
        }
    }
    let definitions = definitions();
    let schema = &tool_definition(definitions, "start_task")
        .expect("checked-in MCP definitions must include start_task")["inputSchema"];
    let mut request = request.clone();
    defaults(&mut request, &schema["$defs"]["TaskRequest"], schema);
    if let Some(goal) = request["goal"].as_str() {
        request["goal"] = Value::String(goal.trim().to_owned());
    }
    if let Some(seconds) = request["limits"]["max_seconds"].as_f64() {
        request["limits"]["max_seconds"] = Value::from(seconds);
    }
    crate::sha256_hex(&serde_json::to_vec(&request).expect("validated task JSON"))
}

pub(crate) fn matches_schema(value: &Value, schema: &Value, root: &Value) -> bool {
    if let Some(reference) = schema["$ref"].as_str() {
        let Some(target) = reference
            .strip_prefix('#')
            .and_then(|path| root.pointer(path))
        else {
            return false;
        };
        if !matches_schema(value, target, root) {
            return false;
        }
    }
    if let Some(alternatives) = schema["anyOf"].as_array()
        && !alternatives
            .iter()
            .any(|item| matches_schema(value, item, root))
    {
        return false;
    }
    if let Some(options) = schema["enum"].as_array()
        && !options.contains(value)
    {
        return false;
    }
    if let Some(constant) = schema.get("const")
        && constant != value
    {
        return false;
    }
    if let Some(kind) = schema["type"].as_str() {
        let correct_type = match kind {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_string(),
            "integer" => value.is_i64() || value.is_u64(),
            "number" => value.is_number(),
            "boolean" => value.is_boolean(),
            "null" => value.is_null(),
            _ => false,
        };
        if !correct_type {
            return false;
        }
    }
    if let Some(object) = value.as_object() {
        if let Some(required) = schema["required"].as_array()
            && required
                .iter()
                .any(|name| name.as_str().is_none_or(|name| !object.contains_key(name)))
        {
            return false;
        }
        for (key, value) in object {
            if let Some(property) = schema["properties"].get(key) {
                if !matches_schema(value, property, root) {
                    return false;
                }
            } else {
                match schema.get("additionalProperties") {
                    Some(Value::Bool(false)) => return false,
                    Some(additional)
                        if additional.is_object() && !matches_schema(value, additional, root) =>
                    {
                        return false;
                    }
                    _ => {}
                }
            }
        }
    }
    if let Some(items) = value.as_array() {
        if !length_matches(items.len(), schema, "minItems", "maxItems") {
            return false;
        }
        if let Some(item_schema) = schema.get("items")
            && !items
                .iter()
                .all(|item| matches_schema(item, item_schema, root))
        {
            return false;
        }
    }
    if let Some(text) = value.as_str() {
        if !length_matches(text.chars().count(), schema, "minLength", "maxLength") {
            return false;
        }
        if let Some(pattern) = schema["pattern"].as_str() {
            let valid = match pattern {
                "^[A-Za-z0-9_-]{1,128}$" => {
                    !text.is_empty()
                        && text.len() <= 128
                        && text
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
                }
                "^[a-f0-9]{64}$" => {
                    text.len() == 64
                        && text
                            .bytes()
                            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
                }
                _ => false,
            };
            if !valid {
                return false;
            }
        }
    }
    if let Some(number) = value.as_f64() {
        for (keyword, passes) in [
            (
                "minimum",
                schema["minimum"]
                    .as_f64()
                    .is_none_or(|limit| number >= limit),
            ),
            (
                "maximum",
                schema["maximum"]
                    .as_f64()
                    .is_none_or(|limit| number <= limit),
            ),
            (
                "exclusiveMinimum",
                schema["exclusiveMinimum"]
                    .as_f64()
                    .is_none_or(|limit| number > limit),
            ),
            (
                "exclusiveMaximum",
                schema["exclusiveMaximum"]
                    .as_f64()
                    .is_none_or(|limit| number < limit),
            ),
        ] {
            if schema.get(keyword).is_some() && !passes {
                return false;
            }
        }
    }
    true
}

fn length_matches(length: usize, schema: &Value, minimum: &str, maximum: &str) -> bool {
    schema[minimum]
        .as_u64()
        .is_none_or(|bound| length as u64 >= bound)
        && schema[maximum]
            .as_u64()
            .is_none_or(|bound| length as u64 <= bound)
}

fn valid_task(task: &Value) -> bool {
    let Some(url) = task["start_url"].as_str() else {
        return false;
    };
    if !valid_http_url(url) {
        return false;
    }
    let Some(values) = task["values"].as_object() else {
        return false;
    };
    if values.len() > 32
        || values.iter().any(|(key, value)| {
            key.chars().count() > 128
                || value
                    .as_str()
                    .is_none_or(|text| text.chars().count() > 4000)
        })
    {
        return false;
    }
    let Some(checks) = task["checks"].as_array() else {
        return false;
    };
    if !checks.iter().all(valid_check) {
        return false;
    }
    if task.get("verification_goal").is_some() && task.get("extract").is_some() {
        return false;
    }
    if let Some(extract) = task.get("extract") {
        let Some(minimum) = extract["mode"].as_str().and_then(minimum_extract_bytes) else {
            return false;
        };
        let maximum = match extract.get("max_bytes") {
            Some(value) => value.as_u64(),
            None => Some(EXTRACT_DEFAULT_MAX_BYTES),
        };
        if !values.is_empty()
            || task["visual"] == true
            || maximum.is_none_or(|bytes| !(minimum..=EXTRACT_MAX_BYTES).contains(&bytes))
        {
            return false;
        }
    }
    if let Some(literals) = task
        .pointer("/privacy/blocked_literals")
        .and_then(Value::as_array)
        && literals.iter().any(|literal| {
            literal
                .as_str()
                .is_none_or(|text| !(1..=256).contains(&text.chars().count()))
        })
    {
        return false;
    }
    true
}

/// Structural v1 envelope size with empty URL/title and empty mode data.
/// A captured page can require a larger budget for its actual URL and title.
fn minimum_extract_bytes(mode: &str) -> Option<u64> {
    match mode {
        "main" => Some(146),
        "text" => Some(150),
        "links" => Some(152),
        "tables" => Some(154),
        _ => None,
    }
}

fn valid_http_url(text: &str) -> bool {
    if text.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return false;
    }
    let Ok(url) = reqwest::Url::parse(text) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || url.port() == Some(0)
    {
        return false;
    }
    // Even an empty username marker is forbidden by the published contract.
    let authority = text
        .split_once("://")
        .map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or_default());
    authority.is_some_and(|authority| !authority.contains('@'))
        && url.username().is_empty()
        && url.password().is_none()
}

fn valid_check(check: &Value) -> bool {
    let Some(kind) = check["kind"].as_str() else {
        return false;
    };
    let target = check
        .get("target")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if target.len() > 512 {
        return false;
    }
    if kind == "route" {
        if !target.is_empty() {
            return false;
        }
    } else if target.is_empty() || rejected_selector(target) {
        return false;
    }
    let expected = &check["expected"];
    match kind {
        "route" | "text" | "value" => expected
            .as_str()
            .is_some_and(|text| text.chars().count() <= 4000 && text.len() <= 4096),
        "visible" => expected.is_boolean(),
        "count" => expected.as_u64().is_some(),
        _ => false,
    }
}

fn rejected_selector(target: &str) -> bool {
    if target.contains(['\n', '\r', '\0']) || target.contains(">>") {
        return true;
    }
    if let Some((prefix, _)) = target.split_once('=')
        && !prefix.is_empty()
        && prefix
            .bytes()
            .all(|byte| byte.is_ascii_alphabetic() || matches!(byte, b'_' | b'-'))
    {
        return true;
    }
    let lowered = target.to_lowercase();
    lowered.starts_with("//")
        || ["xpath=", "text=", ":has-text(", ":text(", "internal:"]
            .iter()
            .any(|marker| lowered.contains(marker))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn request() -> Value {
        json!({"request": {"goal":"Read the page", "start_url":"https://example.test/", "values":{}, "checks":[], "limits":{}, "privacy":{}}})
    }

    #[test]
    fn advertises_the_legacy_tools_and_simple_browser_run() {
        let definitions = tools();
        assert_eq!(definitions.len(), 7);
        for name in [
            "start_task",
            "get_task",
            "cancel_task",
            "read_artifact",
            "capabilities",
            "present_admission",
            "browser_run",
        ] {
            let tool = definitions
                .iter()
                .find(|tool| tool["name"] == name)
                .unwrap();
            assert!(tool["description"].as_str().unwrap().len() > 150);
            assert_eq!(tool["inputSchema"]["additionalProperties"], false);
            assert_eq!(tool["outputSchema"]["type"], "object");
            assert_eq!(
                tool["annotations"]["readOnlyHint"],
                matches!(name, "get_task" | "read_artifact" | "capabilities")
            );
        }
    }

    #[test]
    fn minimal_requests_defaults_and_optional_run_recovery_are_valid() {
        assert_eq!(validate("start_task", &request()), Ok(()));
        for args in [json!({}), json!({"run_id":null}), json!({"run_id":"null"})] {
            assert_eq!(validate("get_task", &args), Ok(()));
        }
        assert_eq!(
            validate(
                "read_artifact",
                &json!({"run_id":"run-1","artifact_id":"a_1"})
            ),
            Ok(())
        );
        assert_eq!(validate("capabilities", &json!({})), Ok(()));
        assert_eq!(validate("unsupported", &json!({})), Err("unknown_tool"));
    }

    #[test]
    fn simple_arguments_expand_to_the_same_validated_task() {
        let minimal = json!({"goal":"  Read the page  ","start_url":"https://example.test/"});
        assert_eq!(validate("browser_run", &minimal), Ok(()));
        let expanded = browser_run_request(&minimal);
        assert_eq!(expanded, request()["request"]);
        assert_eq!(validate("start_task", &json!({"request":expanded})), Ok(()));
        assert_eq!(task_digest(&expanded), task_digest(&request()["request"]));
        let mut tools = tools();
        tools.reverse();
        let simple = tool_definition(&tools, "browser_run").unwrap();
        let task = tool_definition(&tools, "start_task").unwrap();
        assert_eq!(simple["outputSchema"], task["outputSchema"]);
        assert_eq!(simple["annotations"], task["annotations"]);
        for (field, schema) in task["inputSchema"]["$defs"]["TaskRequest"]["properties"]
            .as_object()
            .unwrap()
        {
            if field == "require_confirmation" {
                continue;
            }
            let mut actual = simple["inputSchema"]["properties"][field].clone();
            if matches!(field.as_str(), "values" | "checks" | "limits" | "privacy") {
                actual.as_object_mut().unwrap().remove("default");
            }
            let mut expected = schema.clone();
            if matches!(field.as_str(), "limits" | "privacy") {
                assert!(!actual["description"].as_str().unwrap().contains("Required"));
                actual.as_object_mut().unwrap().remove("description");
                expected.as_object_mut().unwrap().remove("description");
            }
            assert_eq!(actual, expected, "{field}");
        }
    }

    #[test]
    fn simple_and_nested_tasks_share_semantic_and_schema_rejections() {
        let original = request()["request"].clone();
        for (field, invalid) in [
            ("goal", json!("   ")),
            ("goal", json!("x".repeat(4001))),
            ("start_url", json!("https://user:password@example.test/")),
            ("start_url", json!("https://example.test/with space")),
            ("values", json!({"key":1})),
            ("values", json!({"x".repeat(129):"value"})),
            ("values", json!({"key":"x".repeat(4001)})),
            (
                "checks",
                json!([{"kind":"fixture_state","expected":"true"}]),
            ),
            (
                "checks",
                json!([{"kind":"visible","target":"#result","expected":"true"}]),
            ),
            (
                "checks",
                json!([{"kind":"text","target":"xpath=//h1","expected":"hello"}]),
            ),
            ("checks", json!([{"kind":"route","expected":false}])),
            ("limits", json!({"max_seconds":601})),
            ("limits", json!({"max_seconds":0})),
            ("limits", json!({"max_steps":1.5})),
            ("limits", json!({"max_provider_calls":1001})),
            ("privacy", json!({"blocked_literals":[""]})),
            ("mode", json!("unknown")),
            ("visual", json!("true")),
            ("extract", json!({"mode":"text","max_bytes":1})),
        ] {
            let mut invalid_task = original.clone();
            invalid_task[field] = invalid;
            assert_eq!(
                validate("browser_run", &invalid_task),
                Err("invalid_arguments"),
                "{invalid_task}"
            );
            assert_eq!(
                validate("start_task", &json!({"request":invalid_task})),
                Err("invalid_arguments")
            );
        }
        for field in ["values", "checks", "limits", "privacy"] {
            let mut invalid = original.clone();
            invalid[field] = Value::Null;
            assert_eq!(validate("browser_run", &invalid), Err("invalid_arguments"));
        }
        for invalid in [
            Value::Null,
            json!([]),
            json!("{}"),
            json!({}),
            json!({"goal":"Read"}),
        ] {
            assert_eq!(validate("browser_run", &invalid), Err("invalid_arguments"));
        }
        let mut valid = original.clone();
        valid["limits"] = json!({"max_seconds":600});
        assert_eq!(validate("browser_run", &valid), Ok(()));
        valid["extract"] = json!({"mode":"text"});
        assert_eq!(validate("browser_run", &valid), Ok(()));
        valid["values"] = json!({"text":"value"});
        assert_eq!(validate("browser_run", &valid), Err("invalid_arguments"));
    }

    #[test]
    fn confirmation_is_a_positive_nested_request_and_changes_idempotency() {
        let mut confirmed = request();
        let original_digest = task_digest(&confirmed["request"]);
        confirmed["request"]["require_confirmation"] = json!(true);
        assert_eq!(validate("start_task", &confirmed), Ok(()));
        assert_ne!(original_digest, task_digest(&confirmed["request"]));
        for value in [json!(false), Value::Null, json!("true"), json!(1)] {
            confirmed["request"]["require_confirmation"] = value;
            assert_eq!(validate("start_task", &confirmed), Err("invalid_arguments"));
        }
        for field in [
            "require_confirmation",
            "idempotency_key",
            "server_instance_id",
            "grant",
            "approval",
            "reviewed",
            "request",
        ] {
            let mut invalid = request()["request"].clone();
            invalid[field] = json!(true);
            assert_eq!(
                validate("browser_run", &invalid),
                Err("invalid_arguments"),
                "{field}"
            );
        }
    }

    #[test]
    fn workflows_capability_describes_only_supported_entry_points() {
        let definitions = tools();
        let root = &definitions
            .iter()
            .find(|tool| tool["name"] == "capabilities")
            .unwrap()["outputSchema"];
        let schema = &root["properties"]["workflows"];
        let workflows = json!({"simple":{"tool":"browser_run","wait_seconds":60},"confirmed":{"tool":"start_task","require_confirmation":true}});
        assert!(matches_schema(&workflows, schema, root));
        for (path, value) in [
            ("/simple/wait_seconds", json!(600)),
            ("/confirmed/require_confirmation", json!(false)),
            ("/simple/tool", json!("start_task")),
        ] {
            let mut invalid = workflows.clone();
            *invalid.pointer_mut(path).unwrap() = value;
            assert!(!matches_schema(&invalid, schema, root));
        }
    }

    #[test]
    fn idempotency_requires_a_complete_strict_top_level_pair() {
        let mut args = request();
        args["idempotency_key"] = json!("key-1");
        assert_eq!(validate("start_task", &args), Err("invalid_arguments"));
        args["server_instance_id"] = json!("server-1");
        assert_eq!(validate("start_task", &args), Ok(()));
        for value in [
            json!(""),
            json!("space key"),
            json!("a".repeat(129)),
            json!(true),
            Value::Null,
        ] {
            args["idempotency_key"] = value;
            assert_eq!(validate("start_task", &args), Err("invalid_arguments"));
        }
        let mut args = request();
        args["server_instance_id"] = json!("server-1");
        assert_eq!(validate("start_task", &args), Err("invalid_arguments"));
    }

    #[test]
    fn canonical_task_digest_normalizes_goal_member_order_and_schema_defaults() {
        let original = request()["request"].clone();
        let mut explicit = original.clone();
        explicit["goal"] = json!("  Read the page  ");
        explicit["mode"] = json!("isolated");
        explicit["visual"] = json!(false);
        explicit["privacy"]["send_images"] = json!(false);
        explicit["limits"] = json!({"max_seconds":120,"max_steps":12,"max_provider_calls":12,
            "max_input_bytes":262144,"max_output_bytes":262144,"max_stored_bytes":10485760});
        assert_eq!(task_digest(&original), task_digest(&explicit));
        let reordered: Value = serde_json::from_str(r#"{"privacy":{},"limits":{},"checks":[],"values":{},"start_url":"https://example.test/","goal":"Read the page"}"#).unwrap();
        assert_eq!(task_digest(&original), task_digest(&reordered));
        explicit["values"]["query"] = json!("changed");
        assert_ne!(task_digest(&original), task_digest(&explicit));
    }

    #[test]
    fn structured_recovery_schema_has_only_fixed_protocol_fields() {
        for tool in tools()
            .into_iter()
            .filter(|tool| tool["outputSchema"]["$defs"]["TaskResult"].is_object())
        {
            let root = &tool["outputSchema"];
            let schema = &root["$defs"]["TaskResult"]["properties"]["recovery"];
            let recovery = json!({"version":1,"run_id":"run-test","action_ordinal":1,
                "dispatch":"may_have_been_dispatched","reconciliation":"unresolved",
                "continuation_available":false,"next_action":"inspect_result"});
            assert!(matches_schema(&recovery, schema, root));
            assert!(matches_schema(&Value::Null, schema, root));
            assert!(matches_schema(&json!("legacy recovery text"), schema, root));
            let mut with_proof = recovery.clone();
            let proof = crate::task_runner::ActionRecovery {
                action_ordinal: Some(1),
                dispatch: crate::task_runner::RecoveryDispatch::MayHaveBeenDispatched,
                reconciliation: crate::task_runner::RecoveryReconciliation::Unresolved,
                continuation_available: false,
                next_action: crate::task_runner::RecoveryNextAction::InspectResult,
                proof: Some(crate::task_runner::RecoveryProof::default()),
            }
            .to_value()["proof"]
                .clone();
            with_proof["proof"] = proof.clone();
            assert!(matches_schema(&with_proof, schema, root));
            for field in [
                "input_phase",
                "input_completion",
                "released_controls",
                "cdp",
                "origin_guard",
                "effect_correlation",
                "route_basis",
                "proposal_binding",
                "failure_code",
            ] {
                let mut invalid = with_proof.clone();
                invalid["proof"][field] = json!("page-derived private canary");
                assert!(
                    !matches_schema(&invalid, schema, root),
                    "{} {field}",
                    tool["name"]
                );
            }
            for field in proof.as_object().unwrap().keys() {
                let mut incomplete = with_proof.clone();
                incomplete["proof"].as_object_mut().unwrap().remove(field);
                assert!(
                    !matches_schema(&incomplete, schema, root),
                    "{} {field}",
                    tool["name"]
                );
            }
            let mut invalid = recovery;
            invalid["target"] = json!("page-derived text");
            assert!(!matches_schema(&invalid, schema, root));
        }
    }

    #[test]
    fn verification_is_optional_output_evidence_and_cannot_be_supplied_to_start() {
        for tool in tools()
            .into_iter()
            .filter(|tool| tool["outputSchema"]["$defs"]["TaskResult"].is_object())
        {
            let root = &tool["outputSchema"];
            let schema = &root["$defs"]["TaskResult"];
            let mut legacy = json!({"run_id":"run-test","terminal":"queued","usage":{
                "calls":0,"steps":0,"input_bytes":0,"output_bytes":0,"stored_bytes":0
            },"timings":{},"artifact_ids":[]});
            assert!(matches_schema(&legacy, schema, root), "{}", tool["name"]);
            for page_checks in ["not_run", "verified", "not_established"] {
                legacy["verification"] =
                    json!({"page_checks":page_checks,"external_effect":"unknown"});
                assert!(matches_schema(&legacy, schema, root));
            }
            legacy["verification"]["external_effect"] = json!("verified");
            assert!(!matches_schema(&legacy, schema, root));
        }
        let mut supplied = request();
        supplied["verification"] = json!({"page_checks":"verified","external_effect":"unknown"});
        assert_eq!(validate("start_task", &supplied), Err("invalid_arguments"));
        supplied.as_object_mut().unwrap().remove("verification");
        supplied["request"]["verification"] =
            json!({"page_checks":"verified","external_effect":"unknown"});
        assert_eq!(validate("start_task", &supplied), Err("invalid_arguments"));
    }

    #[test]
    fn verification_v2_opt_in_is_strict_and_changes_task_identity() {
        let legacy = request();
        assert_eq!(validate("start_task", &legacy), Ok(()));
        assert!(
            browser_run_request(&legacy["request"])
                .get("verification_goal")
                .is_none()
        );
        for goal in ["page", "business", "unspecified"] {
            let mut args = legacy.clone();
            args["request"]["verification_goal"] = json!(goal);
            assert_eq!(validate("start_task", &args), Ok(()));
            assert_eq!(validate("browser_run", &args["request"]), Ok(()));
            assert_ne!(
                task_digest(&legacy["request"]),
                task_digest(&args["request"])
            );
            assert_eq!(
                browser_run_request(&args["request"])["verification_goal"],
                goal
            );
            let mut invalid = legacy.clone();
            invalid["request"]["extract"] = json!({"mode":"text"});
            invalid["request"]["verification_goal"] = json!(goal);
            assert_eq!(validate("start_task", &invalid), Err("invalid_arguments"));
            assert_eq!(
                validate("browser_run", &invalid["request"]),
                Err("invalid_arguments")
            );
        }
        for goal in [
            Value::Null,
            json!(true),
            json!(2),
            json!({}),
            json!([]),
            json!("verified"),
        ] {
            let mut invalid = legacy.clone();
            invalid["request"]["verification_goal"] = goal;
            assert_eq!(validate("start_task", &invalid), Err("invalid_arguments"));
            assert_eq!(
                validate("browser_run", &invalid["request"]),
                Err("invalid_arguments")
            );
        }
    }

    #[test]
    fn verification_v2_evidence_is_complete_closed_and_shared_by_all_task_surfaces() {
        let definitions = tools();
        let mut schemas = Vec::new();
        for tool in &definitions {
            let Some(schema) =
                tool.pointer("/outputSchema/$defs/TaskResult/properties/verification")
            else {
                continue;
            };
            schemas.push(schema);
            let root = &tool["outputSchema"];
            for goal in ["page", "business", "unspecified"] {
                for state in ["verified", "failed", "unknown", "not_applicable"] {
                    let evidence = json!({"version":2,"goal":goal,"page_checks":"not_established",
                        "data":state,"history":state,"external_effect":"unknown","reasons":["missing_evidence"]});
                    assert!(matches_schema(&evidence, schema, root), "{}", tool["name"]);
                    for field in evidence.as_object().unwrap().keys() {
                        let mut incomplete = evidence.clone();
                        incomplete.as_object_mut().unwrap().remove(field);
                        assert!(
                            !matches_schema(&incomplete, schema, root),
                            "{} {field}",
                            tool["name"]
                        );
                    }
                }
            }
            let evidence = json!({"version":2,"goal":"business","page_checks":"verified",
                "data":"verified","history":"verified","external_effect":"verified","reasons":[]});
            assert!(matches_schema(&evidence, schema, root));
            for (field, value) in [
                ("version", json!(1)),
                ("version", json!("2")),
                ("goal", json!("write")),
                ("page_checks", json!("failed")),
                ("data", json!(true)),
                ("history", json!("not_run")),
                ("external_effect", json!("not_applicable")),
                ("reasons", json!("missing_evidence")),
                ("reasons", json!([true])),
                ("trusted_endpoint", json!("https://example.test/check")),
            ] {
                let mut invalid = evidence.clone();
                invalid[field] = value;
                assert!(
                    !matches_schema(&invalid, schema, root),
                    "{} {field}",
                    tool["name"]
                );
            }
        }
        assert_eq!(schemas.len(), 5);
        assert!(schemas.windows(2).all(|pair| pair[0] == pair[1]));
        let mut forged = request();
        forged["request"]["verification_goal"] = json!("business");
        forged["request"]["verification"] = json!({"version":2,"external_effect":"verified"});
        assert_eq!(validate("start_task", &forged), Err("invalid_arguments"));
        assert_eq!(
            validate("browser_run", &forged["request"]),
            Err("invalid_arguments")
        );
    }

    #[test]
    fn verification_v2_capability_requires_version_and_observer_flag() {
        let definitions = tools();
        let root = &tool_definition(&definitions, "capabilities").unwrap()["outputSchema"];
        let schema = &root["properties"]["verification_v2"];
        assert!(
            !root["required"]
                .as_array()
                .unwrap()
                .contains(&json!("verification_v2"))
        );
        for available in [true, false] {
            let capability = json!({"version":2,"business_observer":available});
            assert!(matches_schema(&capability, schema, root));
            for field in ["version", "business_observer"] {
                let mut missing = capability.clone();
                missing.as_object_mut().unwrap().remove(field);
                assert!(!matches_schema(&missing, schema, root));
            }
            for (field, value) in [
                ("version", json!(1)),
                ("business_observer", json!("true")),
                ("endpoint", json!("https://example.test/")),
            ] {
                let mut invalid = capability.clone();
                invalid[field] = value;
                assert!(!matches_schema(&invalid, schema, root));
            }
        }
    }

    #[test]
    fn extraction_is_optional_and_supports_each_bounded_mode() {
        assert_eq!(validate("start_task", &request()), Ok(()));
        for mode in ["main", "text", "links", "tables"] {
            let mut args = request();
            args["request"]["extract"] = json!({"mode":mode});
            assert_eq!(validate("start_task", &args), Ok(()), "{args}");
            for maximum in [
                minimum_extract_bytes(mode).unwrap(),
                EXTRACT_DEFAULT_MAX_BYTES,
                EXTRACT_MAX_BYTES,
            ] {
                args["request"]["extract"]["max_bytes"] = json!(maximum);
                assert_eq!(validate("start_task", &args), Ok(()), "{args}");
            }
            args["request"]["extract"]["max_bytes"] =
                json!(minimum_extract_bytes(mode).unwrap() - 1);
            assert_eq!(validate("start_task", &args), Err("invalid_arguments"));
        }
    }

    #[test]
    fn extraction_rejects_invalid_shapes_and_conflicting_actions() {
        for extract in [
            Value::Null,
            json!("main"),
            json!([]),
            json!({}),
            json!({"mode":"unknown"}),
            json!({"mode":"main","cache":true}),
            json!({"mode":"main","max_bytes":null}),
            json!({"mode":"main","max_bytes":true}),
            json!({"mode":"main","max_bytes":146.0}),
            json!({"mode":"main","max_bytes":0}),
            json!({"mode":"main","max_bytes":1000001}),
        ] {
            let mut args = request();
            args["request"]["extract"] = extract;
            assert_eq!(
                validate("start_task", &args),
                Err("invalid_arguments"),
                "{args}"
            );
        }
        let mut args = request();
        args["request"]["extract"] = json!({"mode":"text"});
        args["request"]["values"] = json!({"name":"value"});
        assert_eq!(validate("start_task", &args), Err("invalid_arguments"));
        args["request"]["values"] = json!({});
        args["request"]["visual"] = json!(true);
        assert_eq!(validate("start_task", &args), Err("invalid_arguments"));
        args["request"]["visual"] = json!(false);
        assert_eq!(validate("start_task", &args), Ok(()));
        args["request"]["checks"] = json!([{"kind":"text","target":"#status","expected":"ready"}]);
        assert_eq!(validate("start_task", &args), Ok(()));
    }

    #[test]
    fn extraction_minimum_matches_empty_v1_envelopes() {
        for mode in ["main", "text", "links", "tables"] {
            let data = match mode {
                "main" | "text" => json!({"text":""}),
                "links" => json!({"links":[]}),
                "tables" => json!({"tables":[]}),
                _ => unreachable!(),
            };
            let envelope = json!({
                "version":1, "kind":"page_extract", "mode":mode, "url":"", "title":"",
                "source":if mode == "main" {"none"} else {"document"},
                "truncated":false, "truncation_reasons":[], "data":data
            });
            assert_eq!(
                serde_json::to_vec(&envelope).unwrap().len() as u64,
                minimum_extract_bytes(mode).unwrap()
            );
        }
        assert_eq!(minimum_extract_bytes("unknown"), None);
    }

    #[test]
    fn extraction_capability_schema_matches_its_documented_shape() {
        let definition = tools()
            .into_iter()
            .find(|tool| tool["name"] == "capabilities")
            .unwrap();
        let root = &definition["outputSchema"];
        assert!(matches_schema(
            &json!(env!("CARGO_PKG_VERSION")),
            &root["properties"]["server_version"],
            root
        ));
        for addition in ["server_version", "published_form_evidence"] {
            assert!(root["properties"].get(addition).is_some());
            assert!(
                !root["required"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(addition))
            );
        }
        let schema = &root["properties"]["extract"];
        let capability = json!({
            "version":1,"modes":["main","text","links","tables"],
            "default_max_bytes":64000,"max_bytes":1000000
        });
        assert!(matches_schema(&capability, schema, root));
        assert_eq!(capability["default_max_bytes"], EXTRACT_DEFAULT_MAX_BYTES);
        assert_eq!(capability["max_bytes"], EXTRACT_MAX_BYTES);
        assert_eq!(
            tools()[0]["inputSchema"]["$defs"]["ExtractRequest"]["properties"]["max_bytes"]["default"],
            EXTRACT_DEFAULT_MAX_BYTES
        );
        for (field, value) in [
            ("version", json!(2)),
            ("modes", json!(["unknown"])),
            ("max_bytes", json!(1000001)),
            ("default_max_bytes", json!(null)),
            ("cache", json!(true)),
        ] {
            let mut invalid = capability.clone();
            invalid[field] = value;
            assert!(!matches_schema(&invalid, schema, root), "{invalid}");
        }
        let mut missing = capability;
        missing.as_object_mut().unwrap().remove("version");
        assert!(!matches_schema(&missing, schema, root));
    }

    #[test]
    fn action_confirmation_capability_is_optional_and_reports_the_peer_channel() {
        let definition = tools()
            .into_iter()
            .find(|tool| tool["name"] == "capabilities")
            .unwrap();
        let root = &definition["outputSchema"];
        let schema = &root["properties"]["action_confirmation"];
        for (form, channel) in [(false, Value::Null), (true, json!("standard_mcp_form"))] {
            assert!(matches_schema(
                &json!({"modes":["isolated"],"scope":"single_action","peer_form_supported":form,"human_grant_channel":channel}),
                schema,
                root
            ));
        }
        assert!(
            !root["required"]
                .as_array()
                .unwrap()
                .contains(&json!("action_confirmation"))
        );
        for name in ["start_task", "get_task", "cancel_task", "present_admission"] {
            let definition = tools()
                .into_iter()
                .find(|tool| tool["name"] == name)
                .unwrap();
            let root = &definition["outputSchema"];
            let schema = &root["$defs"]["TaskResult"]["properties"]["effect_guarantee"];
            for guarantee in ["none", "unknown"] {
                assert!(matches_schema(&json!(guarantee), schema, root), "{name}");
            }
            assert!(!matches_schema(&json!("verified"), schema, root), "{name}");
        }
    }

    #[test]
    fn rejects_unknown_fields_nulls_and_json_encoded_objects() {
        for args in [
            Value::Null,
            json!([]),
            json!({"approval":true}),
            json!("{}"),
        ] {
            assert_eq!(validate("capabilities", &args), Err("invalid_arguments"));
        }
        for pointer in ["/request/limits", "/request/privacy", "/request"] {
            let mut args = request();
            args.pointer_mut(pointer).unwrap()["grant"] = json!(true);
            assert!(validate("start_task", &args).is_err());
        }
        let mut args = request();
        args["request"]["checks"] = Value::Null;
        assert!(validate("start_task", &args).is_err());
        args = request();
        args["request"] = json!(args["request"].to_string());
        assert!(validate("start_task", &args).is_err());
    }

    #[test]
    fn rejects_invalid_identifiers_digests_and_byte_ranges() {
        for id in ["", "../run", "r.u.n", "⚠", "run\n"] {
            assert!(validate("get_task", &json!({"run_id":id})).is_err());
            assert!(validate("cancel_task", &json!({"run_id":id})).is_err());
        }
        for digest in ["A".repeat(64), "f".repeat(63), "g".repeat(64)] {
            assert!(
                validate(
                    "present_admission",
                    &json!({"run_id":"r","proposal_id":"p","digest":digest})
                )
                .is_err()
            );
        }
        for (key, value) in [
            ("offset", json!(-1)),
            ("offset", json!(1.0)),
            ("limit", json!(0)),
            ("limit", json!(65537)),
            ("limit", json!(true)),
            ("channel", json!("url")),
        ] {
            let mut args = json!({"run_id":"r","artifact_id":"a"});
            args[key] = value;
            assert!(validate("read_artifact", &args).is_err(), "{args}");
        }
    }

    #[test]
    fn rejects_unsafe_urls_and_trims_goal_before_length_validation() {
        for url in [
            "https://example.test:0/",
            "https://example.test:65536/",
            "https://@example.test/",
            "https://u:p@example.test",
            "https://example.test/\n",
            "https://example.test/\u{0085}",
            "file:///tmp/a",
            "/relative",
        ] {
            let mut args = request();
            args["request"]["start_url"] = json!(url);
            assert!(validate("start_task", &args).is_err(), "{url:?}");
        }
        for url in ["https://[::1]:65535/a?q=1#s", "http://localhost:1/"] {
            let mut args = request();
            args["request"]["start_url"] = json!(url);
            assert!(validate("start_task", &args).is_ok());
        }
        let mut args = request();
        args["request"]["goal"] = json!(" ".repeat(4001) + "read");
        assert!(validate("start_task", &args).is_ok());
        args["request"]["goal"] = json!("\n  ");
        assert!(validate("start_task", &args).is_err());
    }

    #[test]
    fn enforces_nested_bounds_and_strict_scalar_types() {
        for (key, value) in [
            ("max_steps", json!(0)),
            ("max_steps", json!(1001)),
            ("max_steps", json!(1.0)),
            ("max_steps", json!(true)),
            ("max_seconds", json!(0)),
            ("max_seconds", json!(601)),
            ("max_seconds", json!("1")),
            ("max_stored_bytes", json!(104857601)),
        ] {
            let mut args = request();
            args["request"]["limits"][key] = value;
            assert!(validate("start_task", &args).is_err(), "{args}");
        }
        let mut args = request();
        args["request"]["viewports"] = json!([]);
        assert!(validate("start_task", &args).is_err());
        args["request"]["viewports"] = json!([{"width":100,"height":4096}]);
        assert!(validate("start_task", &args).is_ok());
        args["request"]["privacy"]["blocked_literals"] = json!([""]);
        assert!(validate("start_task", &args).is_err());
        args["request"]["privacy"]["blocked_literals"] = json!(["private"]);
        assert!(validate("start_task", &args).is_ok());
    }

    #[test]
    fn validates_checks_as_independent_typed_css_queries() {
        let checks = [
            json!({"kind":"route","expected":"https://example.test/"}),
            json!({"kind":"text","target":"#status","expected":"ready"}),
            json!({"kind":"value","target":"input[name=x]","expected":"yes"}),
            json!({"kind":"visible","target":".dialog","expected":false}),
            json!({"kind":"count","target":"li","expected":0}),
        ];
        let mut args = request();
        args["request"]["checks"] = json!(checks);
        assert!(validate("start_task", &args).is_ok());
        for check in [
            json!({"kind":"fixture_state","expected":"ready"}),
            json!({"kind":"route","target":"#status","expected":"/"}),
            json!({"kind":"text","target":"#status","expected":true}),
            json!({"kind":"count","target":"li","expected":1.0}),
            json!({"kind":"visible","target":".dialog","expected":1}),
            json!({"kind":"text","target":"xpath=//a","expected":"yes"}),
            json!({"kind":"text","target":"#x >> button","expected":"yes"}),
            json!({"kind":"text","target":"é".repeat(257),"expected":"yes"}),
            json!({"kind":"text","target":"#x","expected":"é".repeat(2049)}),
        ] {
            args["request"]["checks"] = json!([check]);
            assert!(validate("start_task", &args).is_err(), "{args}");
        }
    }
}
