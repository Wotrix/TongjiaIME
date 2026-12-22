use crate::{Event, Model, Runtime, State};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Instant;

pub const MIN_EVENTS: u64 = 500;
const STEP: u64 = 1500;
const DAY: u64 = 86400;
#[derive(Debug, PartialEq)]
pub enum Due {
    Wait,
    Train,
    Shadow,
}
impl Due {
    pub fn check(state: &State, ts: u64, idle_secs: u64) -> Self {
        if idle_secs < 180 {
            return Self::Wait;
        }
        if let Some(start) = state.shadow {
            return if state.total.saturating_sub(start) >= 100 {
                Self::Shadow
            } else {
                Self::Wait
            };
        }
        if state.total < MIN_EVENTS
            || (state.success_time != 0
                && (ts.saturating_sub(state.success_time) < DAY
                    || state.total.saturating_sub(state.success_total) < STEP))
            || (state.attempt != 0 && state.total.saturating_sub(state.attempt) < STEP)
        {
            return Self::Wait;
        }
        Self::Train
    }
}
#[derive(Clone, Copy, Default, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Report {
    pub n: usize,
    /// Absolute deltas relative to the current serving policy.
    pub top1: f64,
    pub ndcg5: f64,
    pub current_top1: f64,
    pub current_ndcg5: f64,
    pub candidate_top1: f64,
    pub candidate_ndcg5: f64,
    pub candidate_p95_us: u64,
    pub previous_hits: usize,
    pub lost_hits: usize,
    pub initial_previous_hits: usize,
    pub initial_lost_hits: usize,
    pub initial_top1_net_hits: i64,
    pub wins: usize,
    pub losses: usize,
}
fn credit(rank: usize) -> f64 {
    if rank < 5 {
        1. / ((rank + 2) as f64).log2()
    } else {
        0.
    }
}
pub fn evaluate(
    events: &[Event],
    current: Option<&Model>,
    next: &Model,
    cancel: &dyn Fn() -> bool,
) -> Result<Report> {
    ensure!(!events.is_empty(), "empty validation");
    let mut r = Report::default();
    let mut times = Vec::with_capacity(events.len());
    for (i, e) in events.iter().enumerate() {
        if i % 32 == 0 {
            ensure!(!cancel(), "interrupted")
        }
        ensure!(e.valid(), "invalid snapshot");
        let gold = e.display[e.gold_idx];
        // A delayed pass locks the already displayed head. Evaluate that
        // decision separately, otherwise a first-pass regression is invisible.
        if let Some(initial) = &e.initial {
            let hit = |model: &Model| -> Result<bool> {
                Ok(model.order(&initial.rows, false, false)?[0] == initial.gold)
            };
            let old = current.map(hit).transpose()?.unwrap_or(initial.gold == 0);
            let new = hit(next)?;
            r.initial_top1_net_hits += i64::from(new) - i64::from(old);
            r.initial_previous_hits += usize::from(old);
            r.initial_lost_hits += usize::from(old && !new);
        }
        let rank = |model: &Model| -> Result<usize> {
            model
                .order(&e.rows, e.slow, false)?
                .iter()
                .position(|&v| v == gold)
                .ok_or_else(|| anyhow::anyhow!("missing candidate"))
        };
        let old = current.map(rank).transpose()?.unwrap_or(gold);
        let start = Instant::now();
        let new = rank(next)?;
        times.push(start.elapsed().as_micros() as u64);
        r.current_top1 += f64::from(old == 0);
        r.previous_hits += usize::from(old == 0);
        r.lost_hits += usize::from(old == 0 && new != 0);
        r.candidate_top1 += f64::from(new == 0);
        r.current_ndcg5 += credit(old);
        r.candidate_ndcg5 += credit(new);
        r.top1 += f64::from(new == 0) - f64::from(old == 0);
        let diff = credit(new) - credit(old);
        r.ndcg5 += diff;
        r.wins += usize::from(diff > 0.);
        r.losses += usize::from(diff < 0.);
        r.n += 1;
    }
    r.top1 /= r.n as f64;
    r.ndcg5 /= r.n as f64;
    r.current_top1 /= r.n as f64;
    r.candidate_top1 /= r.n as f64;
    r.current_ndcg5 /= r.n as f64;
    r.candidate_ndcg5 /= r.n as f64;
    let index = (r.n * 95).div_ceil(100) - 1;
    r.candidate_p95_us = *times.select_nth_unstable(index).1;
    Ok(r)
}

pub fn evaluate_gate(r: Report) -> bool {
    r.n >= 75
        && r.candidate_p95_us <= 200
        && r.initial_top1_net_hits >= 0
        // A net gain can hide the loss of familiar, correct first choices.
        && r.lost_hits <= r.previous_hits / 50
        && r.initial_lost_hits <= r.initial_previous_hits / 50
        && r.top1 >= 0.
        && r.ndcg5 >= 0.
        && (r.top1 >= 0.005 || r.ndcg5 >= 0.005)
        && r.wins >= r.losses + 3
}

pub fn train(
    rt: &Arc<Runtime>,
    events: &[Event],
    incumbent: Option<&Model>,
    cancel: &dyn Fn() -> bool,
) -> Result<Option<(Model, Report)>> {
    ensure!(
        events.len() >= MIN_EVENTS as usize && events.windows(2).all(|p| p[0].ts <= p[1].ts),
        "invalid time window"
    );
    let (train, validation) = events.split_at(events.len() * 85 / 100);
    let (mut x, mut y, mut sizes) = (vec![], vec![], vec![]);
    for (idx, e) in train.iter().enumerate() {
        if idx % 128 == 0 {
            ensure!(!cancel(), "interrupted")
        }
        ensure!(e.valid(), "bad training event");
        let chosen = &e.rows[e.display[e.gold_idx]];
        if !chosen.movable || e.gold_idx == 0 {
            continue;
        }
        let start = x.len();
        for &id in &e.display[..e.gold_idx] {
            if e.rows[id].movable {
                x.push(e.rows[id].x);
                y.push(0.);
            }
        }
        if x.len() == start {
            continue;
        }
        x.push(chosen.x);
        y.push(1.);
        sizes.push((x.len() - start) as i32);
    }
    if sizes.len() < 32 {
        return Ok(None);
    }
    let text = rt.fit(&x, &y, &sizes, cancel)?;
    let model = Model::load(rt, text, events.len() as u64)?;
    let report = evaluate(validation, incumbent, &model, cancel)?;
    Ok(Some((model, report)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounds() {
        let mut s = State {
            total: 499,
            ..Default::default()
        };
        assert_eq!(Due::check(&s, 90000, 180), Due::Wait);
        s.total = 500;
        assert_eq!(Due::check(&s, 90000, 179), Due::Wait);
        assert_eq!(Due::check(&s, 90000, 180), Due::Train);
        s.attempt = 500;
        assert_eq!(Due::check(&s, 90000, 180), Due::Wait);
        s.success_time = 90000;
        s.success_total = 500;
        s.total = 1999;
        assert_eq!(Due::check(&s, 176400, 180), Due::Wait);
        s.total = 2000;
        assert_eq!(Due::check(&s, 176399, 180), Due::Wait);
        assert_eq!(Due::check(&s, 176400, 180), Due::Train);
    }
    #[test]
    fn gate_rejects_noise_and_regressions() {
        let good = Report {
            n: 200,
            top1: 0.005,
            ndcg5: 0.01,
            wins: 8,
            losses: 4,
            ..Report::default()
        };
        assert!(evaluate_gate(good));
        assert!(evaluate_gate(Report {
            previous_hits: 50,
            lost_hits: 1,
            ..good
        }));
        assert!(!evaluate_gate(Report {
            previous_hits: 49,
            lost_hits: 1,
            ..good
        }));
        assert!(!evaluate_gate(Report {
            initial_previous_hits: 100,
            initial_lost_hits: 3,
            ..good
        }));
        assert!(!evaluate_gate(Report {
            initial_top1_net_hits: -1,
            ..good
        }));
        assert!(!evaluate_gate(Report {
            candidate_p95_us: 201,
            ..good
        }));
        assert!(!evaluate_gate(Report {
            top1: -0.001,
            ..good
        }));
        assert!(!evaluate_gate(Report { wins: 5, ..good }));
        assert!(!evaluate_gate(Report {
            ndcg5: -0.001,
            ..good
        }));
        assert!(!evaluate_gate(Report {
            top1: 0.,
            ndcg5: 0.004,
            ..good
        }));
    }
}
