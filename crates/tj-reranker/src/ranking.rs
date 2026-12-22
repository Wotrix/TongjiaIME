use crate::{native::Booster, Runtime};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tj_core::{AppDomain, Candidate, CandidateSource, WordFlags};
use tj_userdb::UserDb;

pub const SCHEMA: u32 = 2;
pub const WIDTH: usize = 24;
pub type FeatureVector = [f32; WIDTH];
pub const MAX_PAGE: usize = 9;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Row {
    pub x: FeatureVector,
    pub movable: bool,
    pub challenge: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InitialPage {
    pub rows: Vec<Row>,
    /// Index in the pre-personalization page, independent of the later NNLM order.
    pub gold: usize,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Event {
    pub schema: u32,
    pub ts: u64,
    pub slow: bool,
    // Rows retain the production baseline order. Display and label never enter X.
    pub rows: Vec<Row>,
    pub display: Vec<usize>,
    pub gold_idx: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial: Option<InitialPage>,
}
impl Event {
    pub fn valid(&self) -> bool {
        let n = self.rows.len();
        (2..=MAX_PAGE).contains(&n)
            && self.schema == SCHEMA
            && self.ts != 0
            && self.display.len() == n
            && self.gold_idx < n
            && (0..n).all(|i| self.display.contains(&i))
            && self.rows.iter().all(|r| r.x.iter().all(|v| v.is_finite()))
            && self.rows.iter().filter(|r| r.movable).count() >= 2
            && self.initial.as_ref().is_none_or(|page| {
                self.slow
                    && (2..=MAX_PAGE).contains(&page.rows.len())
                    && page.gold < page.rows.len()
                    && page.rows.iter().all(|r| r.x.iter().all(|v| v.is_finite()))
            })
    }
}

/// Snapshot before UserDB sees the selection. Names are kept in memory only to
/// reject stale frames (e.g. a menu action replacing candidates).
pub struct Frame {
    rows: Vec<Row>,
    display: Vec<usize>,
    names: Vec<String>,
    slow: bool,
    initial: Option<(Vec<String>, Vec<Row>)>,
}

impl Frame {
    pub fn capture(
        cands: &[Candidate],
        raw: &str,
        context: &str,
        domain: AppDomain,
        db: &UserDb,
        page: usize,
        slow: bool,
    ) -> Option<Self> {
        if cands.len() < 2
            || raw.is_empty()
            || !raw.bytes().all(|b| b.is_ascii_alphabetic() || b == b'\'')
        {
            return None;
        }
        let py = raw.replace('\'', "");
        let n = py.len();
        let head = &cands[..cands.len().min(page.min(MAX_PAGE))];
        let anchor = head.first()?;
        let context_len = context.chars().count() as f32;
        let words = db.lookup_phrase(&py);
        let mut scoring = db.scoring();
        let prev = &context[context.char_indices().rev().nth(1).map_or(0, |(i, _)| i)..];
        let mut rows = Vec::with_capacity(head.len());
        for (i, c) in head.iter().enumerate() {
            let e = &c.evidence;
            let word = words.iter().find(|w| w.word == c.text);
            let len = c.text.chars().count().max(1) as f64;
            let user = c.flags.contains(WordFlags::USER) || c.source == CandidateSource::UserDict;
            let clean = e.edits.is_clean();
            let movable = !(slow && i == 0)
                && !user
                && !c.flags.contains(WordFlags::PINNED)
                && !c.flags.contains(WordFlags::EMOJI)
                && e.personal_delta <= 0.0
                && c.is_full_coverage(n)
                && matches!(
                    c.source,
                    CandidateSource::Sentence
                        | CandidateSource::SingleChar
                        | CandidateSource::JianpinDict
                )
                && c.text
                    .chars()
                    .all(|ch| ('\u{3400}'..='\u{9fff}').contains(&ch));
            let challenge = (e.edits.total_typos() == 0
                && (!anchor.evidence.edits.is_clean() || clean))
                || tj_ranker::can_challenge_exact(anchor, c, !context.is_empty());
            let x = [
                e.lm_score as f32,
                (e.lm_score / len) as f32,
                e.nnlm_score,
                word.map_or(0., |w| (w.count as f32).ln_1p()),
                len as f32,
                word.map_or(0., |w| UserDb::recency_decay(w.last_used_sec) as f32),
                clean as u8 as f32,
                (e.nnlm_score != 0.) as u8 as f32,
                context_len,
                n as f32,
                (domain == AppDomain::Code) as u8 as f32,
                (domain == AppDomain::Chat) as u8 as f32,
                e.lex_score as f32,
                e.structure_score as f32,
                e.edit_penalty as f32,
                e.neural_raw,
                e.neural_min_lp,
                e.personal_delta as f32,
                scoring.bigram_boost(prev, &c.text) as f32,
                scoring.skip_penalty(&py, &c.text) as f32,
                scoring.fresh_vocab_oov_relief(&c.text) as f32,
                user as u8 as f32,
                e.edits.total_typos() as f32,
                (c.score() / len) as f32,
            ];
            if x.iter().any(|v| !v.is_finite()) {
                return None;
            }
            rows.push(Row {
                x,
                movable,
                challenge,
            });
        }
        if rows.iter().filter(|r| r.movable).count() < 2 {
            return None;
        }
        Some(Self {
            rows,
            display: (0..head.len()).collect(),
            names: head.iter().map(|c| c.text.clone()).collect(),
            slow,
            initial: None,
        })
    }
    pub fn remember_initial(&mut self, previous: Self) {
        self.initial = if previous.slow {
            previous.initial
        } else {
            Some((previous.names, previous.rows))
        };
    }
    pub fn apply(&mut self, candidates: &mut [Candidate], model: &Model) -> bool {
        if candidates.len() < self.rows.len() {
            return false;
        }
        let Ok(order) = model.order(&self.rows, self.slow, true) else {
            return false;
        };
        if order == self.display {
            return false;
        }
        // Each changed pair is disjoint. Preserve the remaining slots and their evidence.
        for (i, &source) in order.iter().enumerate() {
            if source > i {
                candidates.swap(i, source);
            }
        }
        self.display = order;
        true
    }
    pub fn event(&self, candidates: &[Candidate], gold_idx: usize) -> Option<Event> {
        if gold_idx >= self.display.len()
            || self
                .display
                .iter()
                .enumerate()
                .any(|(i, &id)| candidates.get(i).is_none_or(|c| c.text != self.names[id]))
        {
            return None;
        }
        Some(Event {
            schema: SCHEMA,
            ts: crate::now(),
            slow: self.slow,
            rows: self.rows.clone(),
            display: self.display.clone(),
            gold_idx,
            initial: self.initial.as_ref().and_then(|(names, rows)| {
                let gold = names
                    .iter()
                    .position(|name| name == &candidates[gold_idx].text)?;
                Some(InitialPage {
                    rows: rows.clone(),
                    gold,
                })
            }),
        })
    }
}

pub struct Model {
    booster: Mutex<Booster>,
    pub(crate) text: String,
    pub samples: u64,
}
impl Model {
    pub fn load(runtime: &Arc<Runtime>, text: String, samples: u64) -> Result<Self> {
        let booster = Mutex::new(runtime.restore(&text)?);
        Ok(Self {
            booster,
            text,
            samples,
        })
    }
    pub fn weight(&self) -> f64 {
        // The value stays fixed until a gated update. Zero samples denotes a shipped base.
        if self.samples == 0 {
            return 1.;
        }
        let mut prev = (0, 0.);
        for (end, w) in [
            (500, 0.05),
            (1000, 0.12),
            (2000, 0.25),
            (3000, 0.35),
            (10000, 0.48),
            (20000, 0.6),
        ] {
            if self.samples <= end {
                return prev.1
                    + (w - prev.1) * (self.samples - prev.0) as f64 / (end - prev.0) as f64;
            }
            prev = (end, w);
        }
        0.6
    }
    // Same decision for replay and inference. Never wait behind training or disk I/O.
    pub fn order(&self, rows: &[Row], slow: bool, online: bool) -> Result<Vec<usize>> {
        ensure!((2..=MAX_PAGE).contains(&rows.len()), "invalid page");
        let mut x = [[0.; WIDTH]; MAX_PAGE];
        for (dst, row) in x.iter_mut().zip(rows) {
            *dst = row.x
        }
        let start = Instant::now();
        let scores = self
            .booster
            .try_lock()
            .map_err(|_| anyhow::anyhow!("predictor unavailable"))?
            .predict(&x[..rows.len()])?;
        ensure!(
            !online || start.elapsed() <= Duration::from_millis(1),
            "prediction over budget"
        );
        Ok(order(rows, &scores, self.weight(), slow))
    }
}

// A rank prior keeps the existing calibrated order, even where the engine score
// alone would disagree with it. Only adjacent pairs can change on a single pass.
fn order(rows: &[Row], scores: &[f64], weight: f64, slow: bool) -> Vec<usize> {
    let mut ids: Vec<_> = (0..rows.len()).collect();
    let mut i = usize::from(slow);
    let spread = scores.iter().copied().fold(f64::NEG_INFINITY, f64::max)
        - scores.iter().copied().fold(f64::INFINITY, f64::min);
    while i + 1 < rows.len() {
        let stronger = (scores[i + 1] - scores[i]) / spread.max(1.);
        let prior = if i == 0 { 0.085 } else { 0.03 };
        if rows[i].movable
            && rows[i + 1].movable
            && (i != 0 || rows[i + 1].challenge)
            && stronger * weight > (1. - weight) * prior + 0.01
        {
            ids.swap(i, i + 1);
            i += 2;
        } else {
            i += 1
        }
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn protects_pins_anchor_and_displayed_top() {
        let mut rows = vec![
            Row {
                x: [0.; WIDTH],
                movable: true,
                challenge: true
            };
            4
        ];
        let scores = [-1., 1., -1., 1.];
        assert_eq!(order(&rows, &scores, 0.05, false), [0, 1, 3, 2]);
        assert_eq!(order(&rows, &scores, 0.5, false), [1, 0, 3, 2]);
        assert_eq!(order(&rows, &scores, 0.5, true), [0, 1, 3, 2]);
        rows[1].challenge = false;
        rows[3].movable = false;
        assert_eq!(order(&rows, &scores, 0.5, false), [0, 1, 2, 3]);
    }
}
