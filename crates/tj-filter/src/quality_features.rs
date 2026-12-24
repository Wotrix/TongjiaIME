//! 离线训练和运行时共用同一列顺序。只使用解码已有的数值，不编码按键或候选文本。
use tj_core::{Candidate, CandidateSource, EdgeKind};

pub const DIM: usize = 25;

#[inline]
pub fn features(c: &Candidate, head: &Candidate, n: usize) -> [f32; DIM] {
    let e = &c.evidence;
    let edits = e.edits;
    let chars = c.text.chars().count().max(1) as f32;
    let len = c.steps.len().max(1) as f32;
    let mut singles = 0;
    let mut exact = 0;
    let mut min_freq = u32::MAX;
    let mut partial_single = 0;
    for s in &c.steps {
        let one = s.word.chars().nth(1).is_none();
        singles += usize::from(one);
        partial_single += usize::from(one && s.kind != EdgeKind::Exact);
        exact += usize::from(s.kind == EdgeKind::Exact);
        min_freq = min_freq.min(s.freq);
    }
    let suffix = c.steps.last();
    let prev = c.steps.first();
    let lm = (e.lm_score + e.context_delta) as f32;
    [
        chars,
        n as f32 / chars,
        len,
        singles as f32,
        partial_single as f32,
        exact as f32 / len,
        min_freq as f32,
        prev.map_or(0.0, |s| s.word.chars().count() as f32),
        suffix.map_or(0.0, |s| s.word.chars().count() as f32),
        suffix.map_or(0.0, |s| s.freq as f32),
        edits.total_typos() as f32,
        edits.abbrev as f32 + edits.zh_ch_sh_abbrev as f32,
        edits.incomplete_tail as f32,
        lm / chars,
        lm / len,
        e.lex_score as f32 / chars,
        e.structure_score as f32 / chars,
        e.edit_penalty as f32 / chars,
        ((head.intrinsic_ranked_score() - head.evidence.personal_delta.max(0.0))
            - (c.intrinsic_ranked_score() - c.evidence.personal_delta.max(0.0))) as f32,
        (head.evidence.lm_score + head.evidence.context_delta) as f32
            / head.text.chars().count().max(1) as f32
            - lm / chars,
        u8::from(head.steps.len() == 1) as f32,
        u8::from(head.source == CandidateSource::JianpinDict) as f32,
        e.neural_raw,
        e.neural_min_lp_nf,
        e.neural_last_lp,
    ]
}
