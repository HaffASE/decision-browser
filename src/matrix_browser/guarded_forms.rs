use super::{ActionPrecondition, BrowserResult, MatrixPage, failure};
use std::time::Instant;

pub(super) const CAPTURE_FORMS: &str = include_str!("../../assets/guarded_forms.js");

impl ActionPrecondition {
    pub(crate) fn set_submit_expiry(&mut self, expires: Option<Instant>) {
        if let Self::StrictSubmission { expiry, .. } = self {
            *expiry = expires;
        }
    }

    pub(super) fn inner(&self) -> Option<&Self> {
        match self {
            Self::StrictSubmission { existing, .. } => existing.as_deref(),
            _ => Some(self),
        }
    }
}

impl MatrixPage {
    pub(crate) fn enable_strict_forms(&mut self) {
        self.strict_forms = true;
    }

    pub(crate) fn strict_enter_available(&self, target: &str) -> bool {
        self.enter_targets.iter().any(|id| id == target)
    }

    pub(crate) fn strict_submit_available(&self, target: &str) -> bool {
        self.submit_targets.iter().any(|id| id == target)
    }

    pub(crate) fn batch_activity(&self) -> Option<u64> {
        self.cdp.batch_activity()
    }

    #[cfg(test)]
    pub(crate) fn inject_batch_prefix_change(&mut self, traffic: bool) -> BrowserResult<()> {
        self.eval(if traffic {
            "void fetch('/favicon.ico?test'); true"
        } else {
            "document.querySelector('#city').replaceWith(document.querySelector('#city').cloneNode()); true"
        })?;
        Ok(())
    }

    pub(crate) fn capture_batch(
        &mut self,
        targets: &[String],
        submit: &str,
        values: &[Option<&str>],
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<bool> {
        if !self.strict_forms || self.batch_activity().is_none() {
            return Ok(false);
        }
        let expression = format!(
            "globalThis.__matrixBindBatch({}, {}, {})",
            serde_json::to_string(targets)?,
            serde_json::to_string(submit)?,
            serde_json::to_string(values)?
        );
        Ok(self.eval_until(&expression, self.cdp.deadline, guard)? == true)
    }

    // No scoped proposal may be made on a stale provider decision. Drain
    // pending requests before testing the private binding. The caller compares
    // the marker after this probe, including activity seen during evaluation.
    pub(crate) fn batch_is_current(
        &mut self,
        index: usize,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<bool> {
        self.cdp.batch_barrier(guard)?;
        Ok(self.eval_until(
            &format!("globalThis.__matrixBatch?.current({index}) === true"),
            self.cdp.deadline,
            guard,
        )? == true)
    }

    pub(crate) fn verify_batch(
        &mut self,
        completed: usize,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<bool> {
        let ok = self.eval_until(
            &format!("globalThis.__matrixBatch?.verify({completed}) === true"),
            self.cdp.deadline,
            guard,
        )? == true;
        self.cdp.batch_barrier(guard)?;
        Ok(ok)
    }

    pub(crate) fn strict_submission(
        &mut self,
        target: &str,
        entering: bool,
        existing: Option<ActionPrecondition>,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<ActionPrecondition> {
        if !self.strict_forms
            || (entering && !self.strict_enter_available(target))
            || !matches!(
                existing,
                None | Some(ActionPrecondition::Controls(_) | ActionPrecondition::Form(_))
            )
        {
            return Err(failure("target semantics changed after snapshot"));
        }
        let expression = format!(
            "globalThis.__matrixBindSubmission({}, {entering})",
            serde_json::to_string(target)?
        );
        if self.eval_until(&expression, self.cdp.deadline, guard)? != true {
            return Err(failure("target semantics changed after snapshot"));
        }
        Ok(ActionPrecondition::StrictSubmission {
            existing: existing.map(Box::new),
            expiry: None,
        })
    }

    pub(super) fn check_batch_activity(
        &self,
        condition: Option<&ActionPrecondition>,
    ) -> BrowserResult<()> {
        if let Some(ActionPrecondition::Batch { activity, .. }) = condition
            && self.batch_activity() != Some(*activity)
        {
            return Err(failure("target semantics changed after snapshot"));
        }
        Ok(())
    }

    pub(super) fn prepare_batch_step(
        &mut self,
        index: usize,
        operation: &str,
        target: &str,
        value: Option<&str>,
        guard: &dyn Fn() -> BrowserResult<()>,
    ) -> BrowserResult<String> {
        let expression = format!(
            "globalThis.__matrixBatch?.prepare({index}, {}, {}, {}) === true",
            serde_json::to_string(target)?,
            serde_json::to_string(operation)?,
            serde_json::to_string(&value)?
        );
        if self.eval_until(&expression, self.cdp.deadline, guard)? != true {
            return Err(failure("target semantics changed after snapshot"));
        }
        Ok(format!("globalThis.__matrixBatch?.ready({index}) === true"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::run_task_scenario;
    use std::time::Duration;

    const VALUES: [Option<&str>; 2] = [Some("Ada"), Some("Lovelace")];

    fn form(page: &mut MatrixPage) -> BrowserResult<[String; 3]> {
        page.enable_strict_forms();
        page.cdp.evaluate(r#"(() => {
            document.body.innerHTML = '<form><label>First<input required></label><label>Last<input required></label><input type=hidden name=state value=initial><button>Save</button></form>';
            return true;
        })()"#, &page.session)?;
        let snapshot = page.snapshot()?;
        let ids = snapshot["choices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        Ok(ids.try_into().expect("two fields and a button"))
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn action_batches_preflight_all_values_without_input() -> BrowserResult<()> {
        let fixture = crate::matrix_fixtures::start_product("select")?;
        run_task_scenario(&fixture.url, Duration::from_secs(45), &|| Ok(()), |page| {
            for (constraints, value, valid) in [
                ("e.maxLength = 2", "ABC", false),
                ("e.minLength = 3", "AB", false),
                ("e.minLength = 3; e.maxLength = 3", "A😀", true),
                ("e.maxLength = 2", "A😀", false),
                ("e.pattern = '[0-9]+'", "ABC", false),
                ("e.type = 'email'", "invalid", false),
                ("e.type = 'email'", " user@example.org ", false),
                ("e.type = 'url'", "invalid", false),
                ("e.type = 'url'", "https://example.org/", true),
                ("e.setCustomValidity('blocked')", "ABC", false),
                (
                    "e.replaceWith(Object.assign(document.createElement('textarea'), {required:true, maxLength:2}))",
                    "ABC",
                    false,
                ),
            ] {
                form(page)?;
                page.eval(&format!("(() => {{ const e = document.forms[0].elements[1]; {constraints}; return true; }})()"))?;
                page.eval("document.body.oninput = document.body.oninvalid = document.body.onsubmit = () => document.body.dataset.event = 'yes'; true")?;
                let snapshot = page.snapshot()?;
                let ids: Vec<_> = snapshot["choices"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|c| c["id"].as_str().unwrap().to_owned())
                    .collect();
                assert_eq!(ids.len(), 3);
                let activity = page.batch_activity();
                assert_eq!(
                    page.capture_batch(&ids[..2], &ids[2], &[VALUES[0], Some(value)], &|| Ok(()))?,
                    valid,
                    "{constraints}"
                );
                assert_eq!(page.eval("!document.body.dataset.event && Array.from(document.querySelectorAll('[required]')).every(e => !e.value)")?, true);
                assert_eq!(page.batch_activity(), activity);
            }
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn action_batches_live_alias_and_custom_validity() -> BrowserResult<()> {
        let fixture = crate::matrix_fixtures::start_product("select")?;
        run_task_scenario(&fixture.url, Duration::from_secs(45), &|| Ok(()), |page| {
            for mutation in [
                "document.querySelector('label[for]').textContent = 'Changed'",
                "document.body.insertAdjacentHTML('beforeend', '<input aria-label=Surname>')",
                "document.forms[0].elements[1].setCustomValidity('blocked')",
            ] {
                let [first, last, save] = form(page)?;
                let targets = [first, last];
                page.eval("document.forms[0].elements[1].parentElement.firstChild.remove(); document.forms[0].elements[1].id = 'last'; document.forms[0].elements[1].setAttribute('aria-label','Stable'); document.body.insertAdjacentHTML('beforeend','<label for=last>Surname</label>'); true")?;
                let snapshot = page.snapshot()?;
                assert_eq!(snapshot["choices"][1]["label"], "Stable");
                assert!(
                    snapshot["choices"][1]["aliases"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|a| a == "Surname")
                );
                assert!(page.capture_batch(&targets, &save, &VALUES, &|| Ok(()))?);
                assert!(page.batch_is_current(0, &|| Ok(()))?);
                page.eval("document.querySelector('label[for]').textContent = 'Changed'")?;
                assert!(!page.batch_is_current(0, &|| Ok(()))?);
                page.eval("document.querySelector('label[for]').textContent = 'Surname'")?;
                assert!(page.batch_is_current(0, &|| Ok(()))?);
                page.eval(&format!("document.forms[0].elements[0].onfocus = () => {{ {mutation}; document.body.dataset.focused = 'yes'; }}; document.body.onkeydown = document.body.oninput = document.body.onsubmit = () => document.body.dataset.event = 'yes'; true"))?;
                let activity = page.batch_activity().unwrap();
                assert!(
                    page.act_guarded_with_precondition(
                        "fill",
                        &targets[0],
                        VALUES[0],
                        None,
                        Some(&ActionPrecondition::Batch { index: 0, activity }),
                        &|| Ok(())
                    )
                    .is_err()
                );
                assert!(page.input_started());
                assert_eq!(page.eval("document.body.dataset.focused === 'yes' && !document.body.dataset.event && !document.forms[0].elements[0].value")?, true);
                assert_eq!(page.batch_activity(), Some(activity));
                page.eval("delete document.body.dataset.focused; true")?;
            }
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn action_batches_recheck_during_focus_resolution() -> BrowserResult<()> {
        let fixture = crate::matrix_fixtures::start_product("select")?;
        run_task_scenario(&fixture.url, Duration::from_secs(45), &|| Ok(()), |page| {
            for (change, traffic) in [
                ("history.pushState(null, '', location.href)", true),
                (
                    "document.forms[0].elements[1].setCustomValidity('blocked')",
                    false,
                ),
            ] {
                let [first, last, save] = form(page)?;
                let targets = [first, last];
                assert!(page.capture_batch(&targets, &save, &VALUES, &|| Ok(()))?);
                let activity = page.batch_activity().unwrap();
                let check =
                    page.prepare_batch_step(0, "fill", &targets[0], VALUES[0], &|| Ok(()))?;
                // Arrange the event inside Runtime.evaluate resolving the focus
                // handle, after the caller's last successful activity check.
                page.eval(&format!(r#"(() => {{
                    const resolve = globalThis.__matrixTarget;
                    globalThis.__matrixTarget = id => {{
                        globalThis.__matrixTarget = resolve;
                        {change};
                        return resolve(id);
                    }};
                    document.body.onfocusin = document.body.onkeydown = document.body.oninput = () => document.body.dataset.event = 'yes';
                    return true;
                }})()"#))?;
                assert_eq!(page.batch_activity(), Some(activity));
                let condition = ActionPrecondition::Batch { index: 0, activity };
                assert!(
                    page.focus(&targets[0], Some(&condition), Some(&check), &|| Ok(()))
                        .is_err()
                );
                assert_eq!(page.batch_activity() != Some(activity), traffic);
                assert!(!page.input_started());
                assert_eq!(
                    page.eval(
                        "!document.body.dataset.event && document.activeElement === document.body"
                    )?,
                    true
                );
            }
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn action_batches_private_projection_and_focus() -> BrowserResult<()> {
        let fixture = crate::matrix_fixtures::start_product("select")?;
        run_task_scenario(&fixture.url, Duration::from_secs(30), &|| Ok(()), |page| {
            let [first, last, save] = form(page)?;
            let targets = [first, last];
            assert!(page.capture_batch(&targets, &save, &VALUES, &|| Ok(()))?);
            let activity = page.batch_activity().unwrap();
            page.act_guarded_with_precondition(
                "fill",
                &targets[0],
                Some("Ada"),
                None,
                Some(&ActionPrecondition::Batch { index: 0, activity }),
                &|| Ok(()),
            )?;
            page.snapshot()?;
            assert!(page.verify_batch(1, &|| Ok(()))?);
            assert_eq!(page.batch_activity(), Some(activity));
            page.cdp.evaluate(
                r#"(() => {
                const inputs = document.querySelectorAll('input');
                inputs[1].onfocus = () => inputs[2].replaceWith(inputs[2].cloneNode());
                return true;
            })()"#,
                &page.session,
            )?;
            let result = page.act_guarded_with_precondition(
                "fill",
                &targets[1],
                Some("Lovelace"),
                None,
                Some(&ActionPrecondition::Batch { index: 1, activity }),
                &|| Ok(()),
            );
            assert!(result.is_err());
            assert_eq!(
                page.eval("document.querySelectorAll('input')[1].value")?,
                ""
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn action_batches_rejects_indeterminate_and_reverted_hidden_state() -> BrowserResult<()> {
        let fixture = crate::matrix_fixtures::start_product("select")?;
        run_task_scenario(&fixture.url, Duration::from_secs(30), &|| Ok(()), |page| {
            let [first, last, save] = form(page)?;
            let targets = [first, last];
            page.eval("document.querySelector('input').type='checkbox'")?;
            page.eval("document.querySelector('input').indeterminate=true")?;
            page.snapshot()?;
            assert!(!page.capture_batch(&targets, &save, &VALUES, &|| Ok(()))?);
            let [first, last, save] = form(page)?;
            let targets = [first, last];
            assert!(page.capture_batch(&targets, &save, &VALUES, &|| Ok(()))?);
            let activity = page.batch_activity().unwrap();
            page.act_guarded_with_precondition(
                "fill",
                &targets[0],
                Some("Ada"),
                None,
                Some(&ActionPrecondition::Batch { index: 0, activity }),
                &|| Ok(()),
            )?;
            page.eval("document.querySelector('[type=hidden]').value='changed'")?;
            page.snapshot()?;
            page.eval("document.querySelector('[type=hidden]').value='initial'")?;
            assert!(!page.verify_batch(1, &|| Ok(()))?);
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn action_batches_click_cannot_become_native_submission() -> BrowserResult<()> {
        let fixture = crate::matrix_fixtures::start_product("select")?;
        run_task_scenario(&fixture.url, Duration::from_secs(30), &|| Ok(()), |page| {
            page.enable_strict_forms();
            page.cdp.evaluate(
                r#"(() => {
                document.body.innerHTML = '<form><button type="button">Preview</button></form>';
                document.querySelector('button').onclick = e => e.target.type = 'submit';
                document.querySelector('form').onsubmit = e => {
                    document.body.dataset.blocked = String(e.defaultPrevented);
                    e.preventDefault();
                };
                return true;
            })()"#,
                &page.session,
            )?;
            let snapshot = page.snapshot()?;
            let id = snapshot["choices"][0]["id"].as_str().unwrap();
            assert!(page.act("click", id, None).is_err());
            assert_eq!(page.eval("document.body.dataset.blocked")?, "true");
            assert_eq!(page.eval("!!globalThis.__matrixNativeSubmitGuard")?, false);
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn action_batches_image_submit_and_hidden_form_members() -> BrowserResult<()> {
        let fixture = crate::matrix_fixtures::start_product("select")?;
        run_task_scenario(&fixture.url, Duration::from_secs(30), &|| Ok(()), |page| {
            let [first, last, save] = form(page)?;
            let targets = [first, last];
            page.eval("document.querySelector('form').insertAdjacentHTML('beforeend','<select hidden></select>'); true")?;
            page.eval("document.querySelector('select').length = 256")?;
            page.snapshot()?;
            assert!(!page.capture_batch(&targets, &save, &VALUES, &|| Ok(()))?);
            page.eval("document.querySelector('select').remove(); true")?;
            page.snapshot()?;
            page.eval("document.querySelector('[type=hidden]').setAttribute('form','other');true")?;
            assert!(!page.capture_batch(&targets, &save, &VALUES, &|| Ok(()))?);
            page.cdp.evaluate(r#"(() => {
                document.body.innerHTML = '<form><input type=image alt="Save" style="width:80px;height:32px"></form>';
                document.querySelector('form').onsubmit = e => {
                    document.body.dataset.activated = String(!e.defaultPrevented && e.submitter.type === 'image');
                    e.preventDefault();
                };
                return true;
            })()"#, &page.session)?;
            let snapshot = page.snapshot()?;
            assert!(snapshot.get("submitTargets").is_none());
            let image = &snapshot["choices"][0];
            assert_eq!(image["operation"], "click");
            let id = image["id"].as_str().unwrap();
            assert!(page.strict_submit_available(id));
            let permit = page.strict_submission(id, false, None, &|| Ok(()))?;
            page.act_guarded_with_precondition(
                "submit",
                id,
                None,
                None,
                Some(&permit),
                &|| Ok(()),
            )?;
            assert_eq!(page.eval("document.body.dataset.activated")?, "true");
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn action_batches_strict_guard_rechecks_submit_and_enter() -> BrowserResult<()> {
        let fixture = crate::matrix_fixtures::start_product("select")?;
        run_task_scenario(&fixture.url, Duration::from_secs(30), &|| Ok(()), |page| {
            for entering in [false, true] {
                let [first, _, save] = form(page)?;
                page.cdp.evaluate(r#"(() => {
                    document.querySelectorAll('input[required]').forEach(e => e.value = 'ok');
                    document.querySelector('button').onclick = () => document.querySelector('[type=hidden]').value = 'mutated';
                    document.querySelector('form').onsubmit = e => {
                        document.body.dataset.blocked = String(e.defaultPrevented);
                        e.preventDefault();
                    };
                    return true;
                })()"#, &page.session)?;
                page.snapshot()?;
                let (action, target) = if entering {
                    ("enter", first)
                } else {
                    ("submit", save)
                };
                let condition = page.strict_submission(&target, entering, None, &|| Ok(()))?;
                assert!(
                    page.act_guarded_with_precondition(
                        action,
                        &target,
                        None,
                        None,
                        Some(&condition),
                        &|| Ok(())
                    )
                    .is_err()
                );
                assert_eq!(page.eval("document.body.dataset.blocked")?, "true");
                assert_eq!(page.eval("!!globalThis.__matrixNativeSubmitGuard")?, false);
            }
            Ok(())
        })
    }
    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn action_batches_rejects_private_unlabelled_and_mixed_controls() -> BrowserResult<()> {
        let fixture = crate::matrix_fixtures::start_product("select")?;
        run_task_scenario(&fixture.url, Duration::from_secs(45), &|| Ok(()), |page| {
            let [first, last, save] = form(page)?;
            let targets = [first, last];
            for attrs in ["hidden", "disabled", ""] {
                page.eval(&format!("document.querySelector('form').insertAdjacentHTML('beforeend','<input type=checkbox {attrs}>');document.querySelector('[type=checkbox]').indeterminate=true"))?;
                page.snapshot()?;
                assert!(!page.capture_batch(&targets, &save, &VALUES, &|| Ok(()))?);
                page.eval("document.querySelector('[type=checkbox]').remove();true")?;
            }
            page.eval("document.querySelector('form').insertAdjacentHTML('beforeend','<input type=password disabled>');true")?;
            page.snapshot()?;
            assert!(!page.capture_batch(&targets, &save, &VALUES, &|| Ok(()))?);
            page.eval("document.querySelector('[type=password]').remove();document.querySelector('label').firstChild.remove();document.querySelector('input').name='First'")?;
            page.snapshot()?;
            assert!(!page.capture_batch(&targets, &save, &VALUES, &|| Ok(()))?);
            page.eval("document.querySelector('input').placeholder='First'")?;
            page.snapshot()?;
            assert!(page.capture_batch(&targets, &save, &VALUES, &|| Ok(()))?);
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn action_batches_effective_target_and_base_drift() -> BrowserResult<()> {
        let fixture = crate::matrix_fixtures::start_product("select")?;
        run_task_scenario(&fixture.url, Duration::from_secs(45), &|| Ok(()), |page| {
            let [first, last, save] = form(page)?;
            let targets = [first, last];
            page.eval(
                "document.head.insertAdjacentHTML('afterbegin','<base target=_blank>');true",
            )?;
            page.snapshot()?;
            assert!(!page.strict_enter_available(&targets[0]));
            assert!(!page.strict_submit_available(&save));
            assert!(!page.capture_batch(&targets, &save, &VALUES, &|| Ok(()))?);
            assert!(
                page.strict_submission(&save, false, None, &|| Ok(()))
                    .is_err()
            );
            page.eval("document.querySelector('form').target='_self';document.querySelector('button').formTarget=''")?;
            page.snapshot()?;
            assert!(!page.capture_batch(&targets, &save, &VALUES, &|| Ok(()))?);
            page.eval("document.querySelector('button').formTarget='_SeLf'")?;
            page.snapshot()?;
            assert!(page.strict_enter_available(&targets[0]));
            assert!(page.strict_submit_available(&save));
            assert!(page.capture_batch(&targets, &save, &VALUES, &|| Ok(()))?);
            page.eval("document.querySelector('base').href='/changed/'")?;
            assert!(
                page.strict_submission(&save, false, None, &|| Ok(()))
                    .is_err()
            );
            page.cdp.evaluate(r#"(() => {
                document.querySelector('base').target = '_self';
                document.querySelector('button').removeAttribute('formtarget');
                document.querySelector('form').removeAttribute('target');
                document.querySelectorAll('input[required]').forEach(e => e.value = 'ok');
                document.querySelector('button').onclick = () => document.querySelector('base').target = '_blank';
                document.querySelector('form').onsubmit = e => {
                    document.body.dataset.blocked = String(e.defaultPrevented);
                    e.preventDefault();
                };
                return true;
            })()"#, &page.session)?;
            page.snapshot()?;
            let condition = page.strict_submission(&save, false, None, &|| Ok(()))?;
            assert!(
                page.act_guarded_with_precondition(
                    "submit",
                    &save,
                    None,
                    None,
                    Some(&condition),
                    &|| Ok(())
                )
                .is_err()
            );
            assert_eq!(page.eval("document.body.dataset.blocked")?, "true");
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn action_batches_rejects_expired_submit_and_redirected_enter() -> BrowserResult<()> {
        let fixture = crate::matrix_fixtures::start_product("select")?;
        run_task_scenario(&fixture.url, Duration::from_secs(45), &|| Ok(()), |page| {
            let [first, _, save] = form(page)?;
            page.cdp.evaluate(r#"(() => {
                const fields = document.querySelectorAll('input');
                fields[0].onfocus = () => fields[1].focus();
                document.body.onkeydown = document.body.onclick = () => document.body.dataset.input = 'yes';
                return true;
            })()"#, &page.session)?;
            let mut expired = page.strict_submission(&save, false, None, &|| Ok(()))?;
            expired.set_submit_expiry(Some(Instant::now()));
            assert!(
                page.act_guarded_with_precondition(
                    "submit",
                    &save,
                    None,
                    None,
                    Some(&expired),
                    &|| Ok(())
                )
                .is_err()
            );
            let condition = page.strict_submission(&first, true, None, &|| Ok(()))?;
            assert!(
                page.act_guarded_with_precondition(
                    "enter",
                    &first,
                    None,
                    None,
                    Some(&condition),
                    &|| Ok(())
                )
                .is_err()
            );
            assert_eq!(
                page.eval("document.activeElement === document.querySelectorAll('input')[1]")?,
                true
            );
            assert_eq!(page.eval("!!document.body.dataset.input")?, false);
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires installed sandboxed Chrome"]
    fn action_batches_submit_veto_stops_optional_dispatches() -> BrowserResult<()> {
        let fixture = crate::matrix_fixtures::start_product("select")?;
        run_task_scenario(&fixture.url, Duration::from_secs(45), &|| Ok(()), |page| {
            for (event, expected) in [
                ("focus", "focus,blocked"),
                ("keydown", "focus,keydown,blocked,keyup"),
            ] {
                let [first, last, save] = form(page)?;
                let targets = [first, last];
                page.cdp.evaluate(
                    &format!(
                        r#"(() => {{
                    const other = document.body.appendChild(document.createElement('form'));
                    const events = window.inputEvents = [];
                    other.onsubmit = e => {{
                        events.push(e.defaultPrevented ? 'blocked' : 'allowed');
                        e.preventDefault();
                    }};
                    for (const kind of ['focus', 'keydown', 'keyup', 'input']) {{
                        document.forms[0].addEventListener(kind, () => {{
                            events.push(kind);
                            if (kind === '{event}') other.requestSubmit();
                        }}, true);
                    }}
                    return true;
                }})()"#
                    ),
                    &page.session,
                )?;
                page.snapshot()?;
                assert!(page.capture_batch(&targets, &save, &VALUES, &|| Ok(()))?);
                let activity = page.batch_activity().unwrap();
                let result = page.act_guarded_with_precondition(
                    "fill",
                    &targets[0],
                    VALUES[0],
                    None,
                    Some(&ActionPrecondition::Batch { index: 0, activity }),
                    &|| Ok(()),
                );
                assert!(result.is_err());
                assert_eq!(
                    page.cdp
                        .evaluate("window.inputEvents.join(',')", &page.session)?,
                    expected
                );
                assert_eq!(
                    page.eval(
                        "Array.from(document.querySelectorAll('[required]')).every(e => !e.value)"
                    )?,
                    true
                );
                assert_eq!(page.eval("!!globalThis.__matrixNativeSubmitGuard")?, false);
                assert_eq!(page.batch_activity(), Some(activity));
            }
            Ok(())
        })
    }
}
