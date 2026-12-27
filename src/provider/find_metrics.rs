//! One new, private JSONL journal per benchmark process. No request or response
//! strings cross this boundary, including on failed or malformed responses.
use super::{ProviderResult, failure};
use serde_json::{Value, json};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

struct Journal {
    file: File,
    origin: Instant,
    count: u64,
}

impl Journal {
    fn create(path: &Path) -> std::io::Result<Self> {
        if !path.is_absolute() {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        Ok(Self {
            file: options.open(path)?,
            origin: Instant::now(),
            count: 0,
        })
    }

    fn write(&mut self, row: Value) -> ProviderResult<()> {
        writeln!(self.file, "{row}").map_err(|_| failure("benchmark_log_failed"))
    }
}

pub(super) struct Call<'a> {
    log: &'a Mutex<Journal>,
    id: u64,
    kind: &'static str,
    chat: bool,
    input_bytes: usize,
    channel: Option<&'static str>,
}

impl<'a> Call<'a> {
    // Parse the actual wire projection before checking the dispatch deadline.
    // A rejected dispatch must not emit a start or consume a call number.
    pub(super) fn prepare(bytes: &[u8]) -> ProviderResult<Option<Self>> {
        static LOG: OnceLock<std::io::Result<Mutex<Journal>>> = OnceLock::new();
        let Some(path) = std::env::var_os("DECISION_BROWSER_FIND_LOG") else {
            return Ok(None);
        };
        let log = LOG
            .get_or_init(|| Journal::create(Path::new(&path)).map(Mutex::new))
            .as_ref()
            .map_err(|_| failure("benchmark_log_failed"))?;
        let fact = std::env::var("DECISION_BROWSER_FIND_FACT")
            .ok()
            .map(|s| serde_json::from_str::<[String; 2]>(&s))
            .transpose()
            .map_err(|_| failure("benchmark_invalid_fact"))?;
        Self::capture(log, bytes, fact.as_ref()).map(Some)
    }

    fn capture(
        log: &'a Mutex<Journal>,
        bytes: &[u8],
        fact: Option<&[String; 2]>,
    ) -> ProviderResult<Self> {
        let wire: Value =
            serde_json::from_slice(bytes).map_err(|_| failure("provider_request_invalid"))?;
        let decision = wire.get("questions").is_some();
        let channel = if let (true, Some([label, value])) = (decision, fact) {
            if label.is_empty() || value.is_empty() {
                return Err(failure("benchmark_invalid_fact"));
            }
            // Luna carries the same state as encoded JSON inside 'input'.
            let decoded;
            let state = if let Some(input) = wire["input"].as_str() {
                decoded =
                    serde_json::from_str(input).map_err(|_| failure("provider_request_invalid"))?;
                &decoded
            } else {
                &wire["state"]
            };
            Some(fact_channel(&state["page"], label, value))
        } else {
            None
        };
        Ok(Self {
            log,
            id: 0,
            kind: if decision { "decision" } else { "helper" },
            chat: wire.get("messages").is_some(),
            input_bytes: bytes.len(),
            channel,
        })
    }

    pub(super) fn start(&mut self) -> ProviderResult<()> {
        let mut log = self
            .log
            .lock()
            .map_err(|_| failure("benchmark_log_failed"))?;
        log.count += 1;
        self.id = log.count;
        let at = log.origin.elapsed().as_micros();
        log.write(json!({
            "event":"start", "call":self.id, "kind":self.kind, "at_us":at,
            "input_bytes":self.input_bytes, "fact_channel":self.channel,
            "fact_present":self.channel.map(|c| c != "none"),
        }))
    }

    pub(super) fn finish(
        self,
        status: Option<u16>,
        body: &ProviderResult<Vec<u8>>,
    ) -> ProviderResult<()> {
        // Count usage even when the downstream codec rejects an offered choice.
        // Failed HTTP responses keep their normal policy: never drain an error
        // body for measurement, never impute zero usage for a lost receipt.
        let parsed = body
            .as_ref()
            .ok()
            .and_then(|data| serde_json::from_slice::<Value>(data).ok());
        let error = match body {
            Err(e) => Some(e.0.as_str()),
            Ok(_) if parsed.is_none() => Some("provider_response_invalid_json"),
            _ => None,
        };
        let usage = &parsed.as_ref().unwrap_or(&Value::Null)["usage"];
        let (input, output, details) = if self.chat {
            (
                "prompt_tokens",
                "completion_tokens",
                "prompt_tokens_details",
            )
        } else {
            ("input_tokens", "output_tokens", "input_tokens_details")
        };
        let input = usage[input].as_u64();
        let output = usage[output].as_u64();
        let mut log = self
            .log
            .lock()
            .map_err(|_| failure("benchmark_log_failed"))?;
        let at = log.origin.elapsed().as_micros();
        log.write(json!({
            "event":"end", "call":self.id, "kind":self.kind, "at_us":at,
            "http_status":status, "error":error, "output_bytes":body.as_ref().ok().map(Vec::len),
            "input_tokens":input, "output_tokens":output,
            "cache_read":usage[details]["cached_tokens"].as_u64(),
            "cache_write":usage[details]["cache_write_tokens"].as_u64(),
            "usage_source":usage.is_object().then_some("usage"),
            "usage_complete":input.is_some() && output.is_some(),
        }))
    }
}

// Only the current viewport and individual hits are admissible witnesses.
// Neither goals, prior observations, menu labels nor adjacent hits count.
fn fact_channel(state: &Value, label: &str, value: &str) -> &'static str {
    let contains = |text: &str| {
        text.match_indices(label).any(|(index, _)| {
            let rest = &text[index + label.len()..];
            let trimmed =
                rest.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, ':' | '|'));
            !text[..index].ends_with(char::is_alphanumeric)
                && rest.len() != trimmed.len()
                && trimmed.strip_prefix(value).is_some_and(|tail| {
                    !tail.starts_with(char::is_alphanumeric)
                        && !tail
                            .strip_prefix(['.', ','])
                            .is_some_and(|after| after.starts_with(char::is_numeric))
                })
        })
    };
    let viewport = state["page"]["text"].as_str().is_some_and(contains);
    let find = state["find"]["matches"].as_array().is_some_and(|hits| {
        hits.iter()
            .any(|hit| hit["text"].as_str().is_some_and(contains))
    });
    match (viewport, find) {
        (true, true) => "both",
        (true, false) => "viewport",
        (false, true) => "find",
        (false, false) => "none",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::Provider;
    use std::fs;

    #[test]
    fn find_fact_must_be_in_a_single_current_observation() {
        let mut page = json!({
            "page":{"text":"Standard shipping: $50\nStandard shipping: $5.40\nNonStandard shipping: $5"},
            "earlier_page_observations":["Standard shipping: $5"],
            "find":{"matches":[{"text":"Standard shipping"},{"text":"$5"}]}
        });
        let channel = |page: &Value| fact_channel(page, "Standard shipping", "$5");
        assert_eq!(channel(&page), "none");
        page["find"]["matches"][0]["text"] = json!("Standard shipping | $5");
        assert_eq!(channel(&page), "find");
        page["page"]["text"] = json!("Standard shipping\n$5");
        assert_eq!(channel(&page), "both");
        page["find"] = Value::Null;
        assert_eq!(channel(&page), "viewport");
    }

    #[test]
    fn find_journal_records_numeric_receipts_including_rejected_choices_and_unknowns() {
        let path = std::env::temp_dir().join(format!(
            "find-metrics-{}-{}.jsonl",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        assert!(Journal::create(Path::new("relative")).is_err());
        let log = Mutex::new(Journal::create(&path).unwrap());
        assert!(Journal::create(&path).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let fact = ["private_label".to_owned(), "private_value".to_owned()];
        let price = fact.join(": ");
        let state = json!({"page":{"text":"other"},"find":{"matches":[{"text":price}]}});
        for provider in [Provider::Local, Provider::Luna] {
            let request = provider
                .matrix_payload(&price, &state, std::slice::from_ref(&price))
                .unwrap();
            let bytes = serde_json::to_vec(&request).unwrap();
            let mut call = Call::capture(&log, &bytes, Some(&fact)).unwrap();
            assert_eq!(call.channel, Some("find"));
            let receipt = json!({
                "usage":{"input_tokens":500,"output_tokens":0,
                    "input_tokens_details":{"cached_tokens":11,"cache_write_tokens":29},
                    "other":price},
                "model":provider.model(), "answers":{"action":{"type":"choice","choice":"wrong"}}
            });
            assert!(provider.matrix_response(&receipt, 1, 0, 0).is_err());
            call.start().unwrap();
            call.finish(Some(200), &Ok(serde_json::to_vec(&receipt).unwrap()))
                .unwrap();
        }

        let helper = br#"{"messages":[{"content":"private_label: private_value"}]}"#;
        let rejected = Call::capture(&log, helper, Some(&fact)).unwrap();
        assert_eq!(rejected.channel, None);
        assert_eq!(log.lock().unwrap().count, 2);
        for (status, result) in [
            (
                Some(200),
                Ok(br#"{"usage":{"prompt_tokens":10,"completion_tokens":1}}"#.to_vec()),
            ),
            (
                Some(200),
                Ok(br#"{"usage":{"prompt_tokens":"private_value"}}"#.to_vec()),
            ),
            (Some(200), Ok(b"private_message".to_vec())),
            (Some(429), Err(failure("provider_http_429"))),
            (None, Err(failure("provider_request_failed"))),
        ] {
            let mut call = Call::capture(&log, helper, None).unwrap();
            call.start().unwrap();
            call.finish(status, &result).unwrap();
        }
        let raw = fs::read_to_string(&path).unwrap();
        fs::remove_file(path).unwrap();
        assert!(!raw.contains("private"));
        let rows: Vec<Value> = raw
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert_eq!(rows.len(), 14);
        for (index, pair) in rows.as_chunks::<2>().0.iter().enumerate() {
            assert_eq!(pair[0]["event"], "start");
            assert_eq!(pair[1]["event"], "end");
            assert_eq!(pair[0]["call"], index + 1);
            assert_eq!(pair[0]["call"], pair[1]["call"]);
            assert!(pair[0]["at_us"].as_u64() <= pair[1]["at_us"].as_u64());
            assert_eq!(pair[1]["usage_complete"], index < 3);
        }
        assert_eq!(rows[1]["input_tokens"], 500);
        assert_eq!(rows[1]["cache_read"], 11);
        assert_eq!(rows[3]["cache_write"], 29);
        assert_eq!(rows[4]["kind"], "helper");
        assert_eq!(rows[5]["output_tokens"], 1);
        assert!(rows[5]["cache_read"].is_null());
        assert!(rows[7]["input_tokens"].is_null());
        assert_eq!(rows[9]["error"], "provider_response_invalid_json");
        assert_eq!(rows[11]["http_status"], 429);
        assert!(rows[13]["http_status"].is_null());
        assert!(rows[13]["output_bytes"].is_null());
    }
}
