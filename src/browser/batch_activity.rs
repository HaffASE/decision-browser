//! Session-local evidence for grouped actions. Normal settlement intentionally
//! ignores many reads, and navigation announcements are off for checked tasks.
use super::{BrowserResult, Cdp, Instant, NETWORK_SETTLE_TIMEOUT, Value, failure, json};

#[derive(Default)]
pub(super) struct Observer {
    session: Option<String>,
    network: bool,
    fetch: bool,
    activity: Option<u64>,
}

impl Observer {
    pub(super) fn acknowledge(&mut self, method: &str, session: Option<&str>, reply: Option<&str>) {
        if method == "Page.enable" {
            if self.session.is_some() || session.is_none() || session != reply {
                self.activity = None;
                return;
            }
            self.session = session.map(str::to_owned);
            self.activity = Some(0);
        }
        if self.session.as_deref() != session {
            return;
        }
        match method {
            "Network.enable" => self.network = session == reply,
            "Fetch.enable" => self.fetch = session == reply,
            "Network.disable" | "Fetch.disable" | "Page.disable" => self.activity = None,
            _ => {}
        }
    }

    // Count announcements before the existing guard consumes any pause.
    // A single request can increment twice: only equality is meaningful.
    pub(super) fn observe(&mut self, event: &Value) {
        let Some(activity) = self.activity else {
            return;
        };
        let Some(method) = event["method"].as_str() else {
            return;
        };
        if method == "Target.detachedFromTarget" {
            if event["params"]["sessionId"]
                .as_str()
                .is_none_or(|s| Some(s) == self.session.as_deref())
            {
                self.activity = None;
            }
            return;
        }
        let lost = matches!(method, "Inspector.detached" | "Inspector.targetCrashed");
        if !lost
            && !matches!(
                method,
                "Fetch.requestPaused"
                    | "Network.requestWillBeSent"
                    | "Page.frameNavigated"
                    | "Page.navigatedWithinDocument"
                    | "Page.documentOpened"
                    | "Page.windowOpen"
                    | "Runtime.executionContextDestroyed"
                    | "Runtime.executionContextsCleared"
            )
        {
            return;
        }
        match event["sessionId"].as_str() {
            None | Some("") => self.activity = None,
            Some(session) if Some(session) != self.session.as_deref() => {}
            _ if lost => self.activity = None,
            _ => self.activity = activity.checked_add(1),
        }
    }

    fn marker(&self, session: &str) -> Option<u64> {
        if !self.network || !self.fetch || self.session.as_deref() != Some(session) {
            return None;
        }
        self.activity
    }
}

impl Cdp {
    pub(crate) fn batch_activity(&self) -> Option<u64> {
        let (session, _) = self.origin_filter.as_ref()?;
        self.batch_observer.marker(session)
    }

    pub(crate) fn batch_barrier(
        &mut self,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<()> {
        guard()?;
        let (session, _) = self
            .origin_filter
            .as_ref()
            .ok_or_else(|| failure("network guard unavailable"))?;
        let session = session.clone();
        // The renderer's reply acts as a barrier for pending events. The
        // regular network pump remains the only owner of intercepted requests.
        self.call_route_probe(
            "Page.getFrameTree",
            json!({}),
            &session,
            Instant::now() + NETWORK_SETTLE_TIMEOUT,
            guard,
        )?;
        self.resume_network_settlement(guard)?;
        guard()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::TcpListener, thread, time::Duration};
    use tungstenite::Message;

    fn enabled() -> Observer {
        let mut observer = Observer::default();
        for method in ["Page.enable", "Network.enable", "Fetch.enable"] {
            assert_eq!(observer.marker("owned"), None);
            observer.acknowledge(method, Some("owned"), Some("owned"));
        }
        assert_eq!(observer.marker("owned"), Some(0));
        observer
    }

    #[test]
    fn batch_activity_requires_complete_channels_and_exact_ownership() {
        let mut observer = enabled();
        assert_eq!(observer.marker("other"), None);
        observer.observe(&json!({"sessionId":"other","method":"Network.requestWillBeSent"}));
        assert_eq!(observer.marker("owned"), Some(0));
        for event in [
            json!({"method":"Network.requestWillBeSent"}),
            json!({"method":"Inspector.detached","sessionId":"owned"}),
            json!({"method":"Target.detachedFromTarget","params":{"sessionId":"owned"}}),
        ] {
            let mut observer = enabled();
            observer.observe(&event);
            assert_eq!(observer.marker("owned"), None);
        }
        observer.acknowledge("Network.disable", Some("owned"), Some("owned"));
        assert_eq!(observer.marker("owned"), None);
        let mut observer = enabled();
        observer.activity = Some(u64::MAX);
        observer.observe(&json!({"method":"Page.windowOpen","sessionId":"owned"}));
        assert_eq!(observer.marker("owned"), None);
    }

    #[test]
    fn batch_activity_counts_pauses_without_ids_and_document_events() {
        let mut observer = enabled();
        for method in [
            "Fetch.requestPaused",
            "Page.frameNavigated",
            "Page.navigatedWithinDocument",
            "Page.documentOpened",
            "Page.windowOpen",
            "Runtime.executionContextDestroyed",
            "Runtime.executionContextsCleared",
        ] {
            let before = observer.marker("owned").unwrap();
            observer.observe(&json!({"method":method,"sessionId":"owned","params":{}}));
            assert_eq!(observer.marker("owned"), Some(before + 1));
        }
    }

    #[test]
    fn batch_barrier_sees_completed_reads_and_writes_without_simple_navigation() -> BrowserResult<()>
    {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("ws://{}/devtools/browser/test", listener.local_addr()?);
        let (finished, wait) = std::sync::mpsc::channel();
        let peer = thread::spawn(move || -> BrowserResult<()> {
            let (stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(Duration::from_secs(5)))?;
            let mut socket = tungstenite::accept(stream)?;
            for method in [
                "Page.enable",
                "Network.enable",
                "Network.setBypassServiceWorker",
                "Network.setCacheDisabled",
                "Fetch.enable",
                "Page.getFrameTree",
            ] {
                let command: Value = serde_json::from_str(socket.read()?.to_text()?)?;
                assert_eq!(command["method"], method);
                if method == "Page.getFrameTree" {
                    for verb in ["GET", "POST"] {
                        for name in ["Network.requestWillBeSent", "Network.loadingFinished"] {
                            socket.send(Message::Text(json!({"method":name,"sessionId":"owned",
                                "params":{"requestId":verb,"type":"Fetch","request":{"method":verb}}}).to_string().into()))?;
                        }
                    }
                }
                socket.send(Message::Text(
                    json!({"id":command["id"],"sessionId":"owned","result":{}})
                        .to_string()
                        .into(),
                ))?;
            }
            wait.recv_timeout(Duration::from_secs(5))?;
            Ok(())
        });
        let mut cdp = Cdp::connect(&endpoint, Instant::now() + Duration::from_secs(5))?;
        cdp.call("Page.enable", json!({}), Some("owned"))?;
        assert_eq!(cdp.batch_activity(), None);
        cdp.restrict_origin("owned", "https://example.test", false)?;
        assert_eq!(cdp.batch_activity(), Some(0));
        assert!(cdp.batch_barrier(&|| Err(failure("cancelled"))).is_err());
        cdp.batch_barrier(&|| Ok(()))?;
        assert_eq!(cdp.batch_activity(), Some(2));
        assert!(!cdp.track_announcements);
        assert_eq!(cdp.navigation_activity, 0);
        assert!(cdp.network_idle());
        finished.send(())?;
        peer.join().expect("websocket peer panicked")
    }
}
