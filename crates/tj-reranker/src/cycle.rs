use crate::{evaluate, evaluate_gate, train, Due, Model, Runtime, State, Store};
use anyhow::{ensure, Result};
use std::sync::Arc;

impl Store {
    /// One host-scheduled pass. Validate on the tail of the training window,
    /// then on 100 subsequent, previously unseen selections before publishing.
    pub fn cycle(
        &self,
        rt: &Arc<Runtime>,
        live: Option<&Model>,
        state: &mut State,
        ts: u64,
        idle_secs: u64,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Option<Model>> {
        let due = Due::check(state, ts, idle_secs);
        if due == Due::Wait {
            return Ok(None);
        }
        // Clock changes must never move training data into shadow evaluation.
        let (_, events) = self.read(false, state.shadow.unwrap_or(0), cancel)?;
        ensure!(!cancel(), "interrupted");
        // Isolate validation from the online predictor's native scratch buffers.
        let current = live
            .map(|m| Model::load(rt, m.text.clone(), m.samples))
            .transpose()?;
        let incumbent = current.as_ref();
        let mut staged = state.clone();
        let mut publish = false;
        match due {
            Due::Wait => unreachable!(),
            Due::Train => {
                let candidate = train(rt, &events, incumbent, cancel)?;
                ensure!(!cancel(), "interrupted");
                staged.last_report = candidate.as_ref().map(|(_, r)| *r);
                if let Some((m, _)) = candidate.filter(|(_, report)| evaluate_gate(*report)) {
                    self.stage(&m)?;
                    staged.shadow = Some(state.total);
                }
            }
            Due::Shadow => {
                if events.len() < 100 {
                    // Recover from interrupted journal writes without polling every idle tick.
                    staged.shadow = Some(state.total);
                    self.save_state(&staged)?;
                    *state = staged;
                    return Ok(None);
                }
                if let Ok(next) = self.pending(rt) {
                    let report = evaluate(&events, incumbent, &next, cancel)?;
                    ensure!(!cancel(), "interrupted");
                    if evaluate_gate(report) {
                        publish = true;
                        staged.success_time = ts;
                        staged.success_total = state.total;
                    }
                    staged.last_report = Some(report);
                }
                staged.shadow = None;
            }
        }
        ensure!(!cancel(), "interrupted");
        staged.attempt = state.total;
        // Persist the cooldown before publishing. Even a crash between the two
        // renames can only delay the next update, never publish an untested model.
        self.save_state(&staged)?;
        let ready = if publish {
            match self.promote(rt) {
                Ok(model) => Some(model),
                Err(e) => {
                    self.save_state(state)?;
                    return Err(e);
                }
            }
        } else {
            if staged.shadow.is_none() {
                self.discard()?;
            }
            None
        };
        *state = staged;
        Ok(ready)
    }
}
