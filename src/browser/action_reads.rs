//! Advisory reads never extend the mandatory pending-request set. Fetch and
//! Network can arrive in either order, including inside a renderer probe.
use serde_json::Value;
use std::collections::{HashMap, HashSet};

const MAX_READS: usize = 64;

#[derive(Default)]
pub(super) struct ReadTracker {
    // Keep only outstanding IDs across inputs. An old request whose other
    // half arrives during this action cannot count as a new read.
    outstanding: HashSet<String>,
    overflow: bool,
}

pub(super) struct ActionReads {
    frame: String,
    loader: String,
    requests: HashMap<String, Read>,
    pub(super) revision: u64,
    pub(super) invalid: bool,
}

struct Read {
    url_digest: String,
    announced: bool,
    allowed: bool,
    finished: bool,
    failed: bool,
    prefetch: bool,
}

impl ActionReads {
    pub(super) fn matches_frame(&self, frame: &Value) -> bool {
        // A replaced document must use the ordinary loader check. Never
        // transfer a proof to another frame reusing the original loader.
        frame["loaderId"] != self.loader || frame["id"] == self.frame
    }

    pub(super) fn pending(&self) -> bool {
        self.requests.values().any(|r| !r.prefetch && !r.finished)
    }

    pub(super) fn saw_read(&self) -> bool {
        self.requests.values().any(|r| !r.prefetch)
    }

    pub(super) fn all_failed(&self) -> bool {
        self.saw_read()
            && self
                .requests
                .values()
                .all(|r| r.prefetch || (r.finished && r.failed))
    }

    fn start(&mut self, id: &str, params: &Value, allowed: Option<bool>) {
        if params["frameId"].as_str().is_some_and(|f| f != self.frame) {
            return;
        }
        let Some(url) = params["request"]["url"].as_str() else {
            self.invalid = true;
            return;
        };
        if params["frameId"] != self.frame
            || (allowed.is_none() && params["loaderId"] != self.loader)
            || allowed == Some(false)
            || params.get("redirectResponse").is_some()
            || params.get("redirectedRequestId").is_some()
            || (self.requests.len() >= MAX_READS && !self.requests.contains_key(id))
        {
            self.invalid = true;
            return;
        }
        let digest = crate::sha256_hex(url.as_bytes());
        let prefetch = params["request"]["headers"]
            .as_object()
            .is_some_and(|headers| {
                headers.iter().any(|(key, value)| {
                    key.eq_ignore_ascii_case("next-router-prefetch")
                        || (key.eq_ignore_ascii_case("purpose")
                            || key.eq_ignore_ascii_case("sec-purpose"))
                            && value
                                .as_str()
                                .is_some_and(|s| s.eq_ignore_ascii_case("prefetch"))
                })
            });
        let read = self.requests.entry(id.to_owned()).or_insert_with(|| {
            if !prefetch {
                self.revision += 1;
            }
            Read {
                url_digest: digest.clone(),
                announced: false,
                allowed: false,
                finished: false,
                failed: false,
                prefetch,
            }
        });
        // A repeated start may be a redirect or reuse of the ID. Never
        // let a terminal event certify the old chain under new semantics.
        let stage = if allowed.is_some() {
            &mut read.allowed
        } else {
            &mut read.announced
        };
        if read.finished || *stage || read.url_digest != digest {
            self.invalid = true;
        }
        *stage = true;
        read.prefetch |= prefetch;
    }
}

impl ReadTracker {
    pub(super) fn begin(&self, frame: &str, loader: &str) -> ActionReads {
        ActionReads {
            frame: frame.to_owned(),
            loader: loader.to_owned(),
            requests: HashMap::new(),
            revision: 0,
            invalid: self.overflow || frame.is_empty() || loader.is_empty(),
        }
    }

    pub(super) fn observe(
        &mut self,
        reads: Option<&mut ActionReads>,
        method: &str,
        params: &Value,
        allowed: Option<bool>,
    ) {
        match method {
            "Network.requestWillBeSent" | "Fetch.requestPaused" => {
                let (kind, key) = if allowed.is_some() {
                    ("resourceType", "networkId")
                } else {
                    ("type", "requestId")
                };
                if params["request"]["method"] != "GET"
                    || !matches!(params[kind].as_str(), Some("Fetch" | "XHR"))
                {
                    return;
                }
                let Some(id) = params[key].as_str().filter(|s| !s.is_empty()) else {
                    if let Some(reads) = reads {
                        reads.invalid = true;
                    }
                    return;
                };
                if self.outstanding.len() >= MAX_READS && !self.outstanding.contains(id) {
                    // Once an outstanding ID is lost we cannot establish an
                    // exact start boundary again on this CDP connection.
                    self.overflow = true;
                    if let Some(reads) = reads {
                        reads.invalid = true;
                    }
                    return;
                }
                let new = self.outstanding.insert(id.to_owned());
                if let Some(reads) = reads
                    && (new || reads.requests.contains_key(id))
                {
                    reads.start(id, params, allowed);
                }
            }
            "Network.responseReceived" | "Network.loadingFinished" | "Network.loadingFailed" => {
                let Some(id) = params["requestId"].as_str().filter(|id| !id.is_empty()) else {
                    if let Some(reads) = reads {
                        reads.invalid = true;
                    }
                    return;
                };
                let terminal = method != "Network.responseReceived";
                if terminal {
                    self.outstanding.remove(id);
                }
                let Some(reads) = reads else { return };
                let Some(read) = reads.requests.get_mut(id) else {
                    return;
                };
                if read.prefetch || read.finished {
                    return;
                }
                if terminal {
                    read.finished = true;
                    reads.revision += 1;
                    reads.invalid |= !read.announced || !read.allowed;
                    read.failed |= method == "Network.loadingFailed";
                } else {
                    read.failed |= params["response"]["status"]
                        .as_u64()
                        .is_none_or(|s| s >= 400);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn start(id: &str, pause: bool) -> Value {
        let mut event = json!({
            "frameId":"main", "request":{"method":"GET","url":"https://example.org/list"},
            "requestId":id, "loaderId":"loader", "type":"Fetch"
        });
        if pause {
            event["networkId"] = json!(id);
            event["resourceType"] = json!("Fetch");
            event["requestId"] = json!("intercept");
        }
        event
    }

    fn send(tracker: &mut ReadTracker, reads: &mut Option<ActionReads>, params: Value) {
        let allow = params.get("networkId").map(|_| true);
        let method = if allow.is_some() {
            "Fetch.requestPaused"
        } else {
            "Network.requestWillBeSent"
        };
        tracker.observe(reads.as_mut(), method, &params, allow);
    }

    #[test]
    fn mandatory_events_still_block_and_disqualify_reuse() -> super::super::BrowserResult<()> {
        use super::super::{BrowserResult, Cdp};
        use std::net::TcpListener;
        use std::time::{Duration, Instant};

        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let peer = std::thread::spawn(move || -> BrowserResult<()> {
            let (stream, _) = listener.accept()?;
            tungstenite::accept(stream)?;
            Ok(())
        });
        let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(5))?;
        peer.join().expect("test WebSocket peer panicked")?;
        cdp.track_announcements = true;
        cdp.origin_filter = Some(("owned".into(), "https://example.org".into()));
        cdp.begin_action_reads("main", "loader");
        let mut event = json!({"sessionId":"other","method":"Network.requestWillBeSent","params":start("one",false)});
        cdp.process_network_event(&event, None)?;
        assert!(!cdp.action_reads.as_ref().unwrap().saw_read());
        event["sessionId"] = json!("owned");
        cdp.process_network_event(&event, None)?;
        assert!(cdp.action_reads.as_ref().unwrap().pending());
        assert!(cdp.network_idle());
        event["params"]["requestId"] = json!("two");
        event["params"]["request"]["method"] = json!("POST");
        cdp.process_network_event(&event, None)?;
        assert!(cdp.action_reads.take().unwrap().invalid);
        assert!(!cdp.network_idle());
        assert!(cdp.pending_network.contains_key("two"));
        Ok(())
    }

    #[test]
    fn either_order_preserves_terminal_revision_and_does_not_count_old_reads() {
        for first in [true, false] {
            let mut tracker = ReadTracker::default();
            send(&mut tracker, &mut None, start("old", first));
            let mut reads = Some(tracker.begin("main", "loader"));
            send(&mut tracker, &mut reads, start("old", !first));
            assert!(!reads.as_ref().unwrap().saw_read());
            send(&mut tracker, &mut reads, start("new", first));
            send(&mut tracker, &mut reads, start("new", !first));
            let reads = reads.as_mut().unwrap();
            assert!(reads.pending());
            assert_eq!(reads.revision, 1);
            for _ in 0..2 {
                tracker.observe(
                    Some(reads),
                    "Network.loadingFinished",
                    &json!({"requestId":"new"}),
                    None,
                );
            }
            assert!(!reads.pending());
            assert_eq!(reads.revision, 2);
            assert!(!reads.all_failed() && !reads.invalid);
        }
    }

    #[test]
    fn only_main_frame_gets_contribute_to_the_action_wait() {
        let mut tracker = ReadTracker::default();
        let mut reads = Some(tracker.begin("main", "loader"));
        for (i, kind) in ["Image", "EventSource", "WebSocket", "Prefetch"]
            .iter()
            .enumerate()
        {
            let mut event = start(&i.to_string(), false);
            event["type"] = json!(kind);
            send(&mut tracker, &mut reads, event);
        }
        let mut child = start("child", false);
        child["frameId"] = json!("other");
        send(&mut tracker, &mut reads, child);
        let mut prefetch = start("prefetch", false);
        prefetch["request"]["headers"] = json!({"Sec-Purpose":"prefetch"});
        send(&mut tracker, &mut reads, prefetch);
        send(&mut tracker, &mut reads, start("prefetch", true));
        let reads = reads.unwrap();
        assert!(!reads.invalid && !reads.pending() && !reads.saw_read());
        assert_eq!(reads.revision, 0);
    }

    #[test]
    fn denial_missing_pause_and_reused_ids_cannot_certify_a_read() {
        for case in ["denied", "missing", "reused", "mismatch", "duplicate"] {
            let mut tracker = ReadTracker::default();
            let mut reads = Some(tracker.begin("main", "loader"));
            send(&mut tracker, &mut reads, start("id", false));
            let mut pause = start("id", true);
            if case == "mismatch" {
                pause["request"]["url"] = json!("https://example.org/other");
            }
            if case == "duplicate" {
                send(&mut tracker, &mut reads, start("id", false));
            }
            if case != "missing" {
                tracker.observe(
                    reads.as_mut(),
                    "Fetch.requestPaused",
                    &pause,
                    Some(case != "denied"),
                );
            }
            tracker.observe(
                reads.as_mut(),
                "Network.loadingFinished",
                &json!({"requestId":"id"}),
                None,
            );
            if case == "reused" {
                send(&mut tracker, &mut reads, start("id", false));
            }
            assert!(reads.unwrap().invalid, "{case}");
        }
    }

    #[test]
    fn failure_does_not_mask_the_remaining_xhr() {
        for status in [None, Some(404), Some(503)] {
            let mut tracker = ReadTracker::default();
            let mut reads = Some(tracker.begin("main", "loader"));
            for id in ["1", "2"] {
                for paused in [false, true] {
                    let mut event = start(id, paused);
                    event[if paused { "resourceType" } else { "type" }] = json!("XHR");
                    send(&mut tracker, &mut reads, event);
                }
            }
            if let Some(code) = status {
                tracker.observe(
                    reads.as_mut(),
                    "Network.responseReceived",
                    &json!({"requestId":"1","response":{"status":code}}),
                    None,
                );
            }
            tracker.observe(
                reads.as_mut(),
                if status.is_some() {
                    "Network.loadingFinished"
                } else {
                    "Network.loadingFailed"
                },
                &json!({"requestId":"1"}),
                None,
            );
            let mut reads = reads.unwrap();
            assert!(!reads.all_failed() && reads.pending() && !reads.invalid);
            assert_eq!(reads.revision, 3);
            // The successful branch may still be rendering a result after
            // both requests finish. Only two failures can end that wait.
            let second = if status == Some(404) { 200 } else { 503 };
            tracker.observe(
                Some(&mut reads),
                "Network.responseReceived",
                &json!({"requestId":"2","response":{"status":second}}),
                None,
            );
            tracker.observe(
                Some(&mut reads),
                "Network.loadingFinished",
                &json!({"requestId":"2"}),
                None,
            );
            assert_eq!(reads.all_failed(), second == 503);
            assert!(!reads.pending());
            assert_eq!(reads.revision, 4);
        }
    }

    #[test]
    fn ambiguous_and_overflowing_reads_never_allow_acceleration() {
        for (field, value) in [
            ("loaderId", json!("new")),
            ("requestId", json!("")),
            ("redirectResponse", json!({})),
        ] {
            let mut tracker = ReadTracker::default();
            let mut reads = Some(tracker.begin("main", "loader"));
            let mut event = start("id", false);
            event[field] = value;
            send(&mut tracker, &mut reads, event);
            assert!(reads.unwrap().invalid);
        }
        let mut tracker = ReadTracker::default();
        let mut reads = Some(tracker.begin("main", "loader"));
        for i in 0..=64 {
            let id = i.to_string();
            send(&mut tracker, &mut reads, start(&id, false));
            send(&mut tracker, &mut reads, start(&id, true));
            tracker.observe(
                reads.as_mut(),
                "Network.loadingFinished",
                &json!({"requestId":id}),
                None,
            );
            assert_eq!(reads.as_ref().unwrap().invalid, i == 64);
        }
    }
}
