use decision_browser_rust_cdp::browser::{BrowserResult, MatrixPage};
use serde_json::{Value, json};
use std::thread;
use std::time::{Duration, Instant};

pub struct Driver<'a> {
    page: &'a mut MatrixPage,
    url: &'a str,
    trace: &'a mut Vec<String>,
    snapshot: Value,
    version: usize,
    step: usize,
    ack: usize,
}

impl<'a> Driver<'a> {
    pub fn new(
        page: &'a mut MatrixPage,
        url: &'a str,
        trace: &'a mut Vec<String>,
    ) -> BrowserResult<Self> {
        let mut driver = Self {
            page,
            url,
            trace,
            snapshot: Value::Null,
            version: 0,
            step: 0,
            ack: 0,
        };
        driver.refresh()?;
        if !driver.ready(0)? {
            return Err("incomplete: board did not start idle with acknowledgement zero".into());
        }
        Ok(driver)
    }

    pub fn check(&mut self, order: &[&str; 6], done: &[&str], notice: &str) -> BrowserResult<bool> {
        self.refresh()?;
        let checks = page_checks(self.url, order, done, notice);
        let passed = self.page.read_public_checks(&checks)?;
        let controls = self.matches_controls(order, done)?;
        if !passed || !controls {
            self.trace.push(format!(
                "step={} snapshot={} UI mismatch group={passed} controls={controls} expected_order={order:?} expected_done={done:?} expected_notice={notice:?}",
                self.step, self.version
            ));
        }
        Ok(passed && controls)
    }

    pub fn reverse(&mut self) -> BrowserResult<()> {
        let before = self.select_ids()?;
        let target = self.control("click", "Обратный порядок")?;
        self.dispatch("click", &target, None, "reverse rows")?;
        let after = self.select_ids()?;
        if !before.iter().rev().eq(after.iter()) {
            return Err("incomplete: reverse control did not reverse the six visible rows".into());
        }
        if !self.ready(self.ack)? {
            return Err("incomplete: row reversal changed acknowledgement or busy state".into());
        }
        Ok(())
    }

    pub fn position(&self, id: &str) -> BrowserResult<usize> {
        self.select_ids()?
            .iter()
            .position(|candidate| candidate == id)
            .ok_or_else(|| format!("incomplete: no visible row for {id}").into())
    }

    pub fn id_at(&self, position: usize) -> BrowserResult<String> {
        self.select_ids()?
            .get(position)
            .cloned()
            .ok_or_else(|| format!("incomplete: no visible row at position {position}").into())
    }

    /// Report the browser observation, even when only the page was corrupted.
    pub fn done_ids(&self) -> BrowserResult<Vec<String>> {
        let selects = self
            .choices()?
            .iter()
            .filter(|c| c["operation"] == "select");
        Ok(self
            .select_ids()?
            .into_iter()
            .zip(selects)
            .filter_map(|(id, control)| (control["current"] == "done").then_some(id))
            .collect())
    }

    pub fn save(&mut self, id: &str, status: &str) -> BrowserResult<()> {
        if !matches!(status, "open" | "done") {
            return Err("incomplete: unsupported status".into());
        }
        self.refresh()?;
        let label = format!("Статус {id} · Отчёт");
        let target = self.control("select", &label)?;
        let current = self
            .choices()?
            .iter()
            .find(|choice| choice["id"] == target)
            .and_then(|choice| choice["current"].as_str())
            .ok_or("incomplete: selected row has no current value")?;
        if current != status {
            self.dispatch("select", &target, Some(status), id)?;
        } else {
            self.trace.push(format!(
                "step={} snapshot={} keep selected {id}={status} ack={}",
                self.step, self.version, self.ack
            ));
        }
        let target = self.control("click", &format!("Сохранить {id} · Отчёт"))?;
        self.dispatch("click", &target, None, id)?;
        let expected = self.ack + 1;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if self.ready(expected)? {
                self.ack = expected;
                self.refresh()?;
                self.trace.push(format!(
                    "step={} snapshot={} confirmed {id}={status} ack={}",
                    self.step, self.version, self.ack
                ));
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "incomplete: save {id}={status} did not reach acknowledgement {expected}"
                )
                .into());
            }
            thread::sleep(Duration::from_millis(10));
            self.refresh()?;
        }
    }

    fn ready(&mut self, ack: usize) -> BrowserResult<bool> {
        self.page.read_public_checks(&[
            json!({"kind":"text","target":"#ack","expected":ack.to_string()}),
            json!({"kind":"text","target":"#busy","expected":"idle"}),
        ])
    }

    fn refresh(&mut self) -> BrowserResult<()> {
        self.version += 1;
        self.trace.push(format!(
            "step={} snapshot={} observing ack={}",
            self.step, self.version, self.ack
        ));
        self.snapshot = self.page.snapshot()?;
        if self.snapshot["oversized"] != false || self.snapshot["url"] != self.url {
            return Err("incomplete: missing, oversized or unexpected page observation".into());
        }
        let selected: Vec<_> = self
            .choices()?
            .iter()
            .filter(|choice| choice["operation"] == "select")
            .map(|choice| json!({"label":choice["label"],"current":choice["current"],"target":choice["id"]}))
            .collect();
        self.trace.push(format!(
            "step={} snapshot={} selected={} ack={}",
            self.step,
            self.version,
            serde_json::to_string(&selected)?,
            self.ack
        ));
        Ok(())
    }

    fn dispatch(
        &mut self,
        operation: &str,
        target: &str,
        value: Option<&str>,
        id: &str,
    ) -> BrowserResult<()> {
        self.step += 1;
        self.trace.push(format!(
            "step={} snapshot={} operation={operation} row={id} target={target} value={value:?} ack={}",
            self.step, self.version, self.ack
        ));
        self.page.act(operation, target, value)?;
        self.refresh()
    }

    fn choices(&self) -> BrowserResult<&[Value]> {
        self.snapshot["choices"]
            .as_array()
            .map(Vec::as_slice)
            .ok_or_else(|| "incomplete: page observation has no controls".into())
    }

    fn control(&self, operation: &str, label: &str) -> BrowserResult<String> {
        let matches: Vec<_> = self
            .choices()?
            .iter()
            .filter(|choice| choice["operation"] == operation && choice["label"] == label)
            .collect();
        if matches.len() != 1 {
            return Err(format!(
                "incomplete: expected one {operation} control {label:?}, observed {}",
                matches.len()
            )
            .into());
        }
        matches[0]["id"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| "incomplete: control has no browser identifier".into())
    }

    fn select_ids(&self) -> BrowserResult<Vec<String>> {
        self.choices()?
            .iter()
            .filter(|choice| choice["operation"] == "select")
            .map(|choice| {
                choice["label"]
                    .as_str()
                    .and_then(|label| label.strip_prefix("Статус TASK-"))
                    .and_then(|label| label.strip_suffix(" · Отчёт"))
                    .filter(|suffix| {
                        !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit())
                    })
                    .map(|suffix| format!("TASK-{suffix}"))
                    .ok_or_else(|| "incomplete: unexpected public row identity".into())
            })
            .collect()
    }

    fn matches_controls(&self, order: &[&str; 6], done: &[&str]) -> BrowserResult<bool> {
        if !self
            .select_ids()?
            .iter()
            .map(String::as_str)
            .eq(order.iter().copied())
        {
            return Ok(false);
        }
        let choices = self.choices()?;
        if choices.len() != 13 {
            return Ok(false);
        }
        for id in order {
            let label = format!("Статус {id} · Отчёт");
            let select = choices
                .iter()
                .find(|choice| choice["operation"] == "select" && choice["label"] == label);
            let Some(select) = select else {
                return Ok(false);
            };
            let status = if done.contains(id) { "done" } else { "open" };
            if select["tag"] != "SELECT"
                || select["current"] != status
                || select["options"]
                    != json!([
                        {"value":"open","label":"Open","disabled":false},
                        {"value":"done","label":"Done","disabled":false}
                    ])
            {
                return Ok(false);
            }
            let save_label = format!("Сохранить {id} · Отчёт");
            if choices
                .iter()
                .filter(|choice| choice["operation"] == "click" && choice["label"] == save_label)
                .count()
                != 1
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

fn page_checks(url: &str, order: &[&str; 6], done: &[&str], notice: &str) -> Vec<Value> {
    let mut checks = Vec::new();
    for (index, id) in order.iter().enumerate() {
        let row = format!("#tasks > [data-task-id=\"{id}\"]:nth-child({})", index + 1);
        let (value, label) = if done.contains(id) {
            ("done", "Done")
        } else {
            ("open", "Open")
        };
        checks.extend([
            json!({"kind":"text","target":format!("{row} .identity"),"expected":format!("{id} · Отчёт")}),
            json!({"kind":"visible","target":format!("{row} select"),"expected":true}),
            json!({"kind":"value","target":format!("{row} select"),"expected":value}),
            json!({"kind":"text","target":format!("{row} select option:checked"),"expected":label}),
        ]);
    }
    checks.extend([
        json!({"kind":"route","expected":url}),
        json!({"kind":"count","target":"#tasks > [data-task-id]","expected":6}),
        json!({"kind":"count","target":"#tasks select","expected":6}),
        json!({"kind":"count","target":"#tasks button","expected":6}),
        json!({"kind":"text","target":"#notice","expected":notice}),
    ]);
    checks
}

#[test]
fn complete_page_checks_cover_all_six_identities_and_stay_in_budget() {
    let order = [
        "TASK-101", "TASK-102", "TASK-103", "TASK-104", "TASK-105", "TASK-106",
    ];
    let checks = page_checks(
        "http://127.0.0.1/",
        &order,
        &["TASK-103"],
        "Сохранено TASK-103",
    );
    assert_eq!(checks.len(), 29);
    for (index, id) in order.iter().enumerate() {
        for check in &checks[index * 4..index * 4 + 4] {
            let target = check["target"].as_str().unwrap();
            assert!(target.contains(id));
            assert!(target.contains(&format!(":nth-child({})", index + 1)));
        }
    }
    assert_eq!(checks[10]["expected"], "done");
    assert_eq!(checks[22]["expected"], "open");
}
