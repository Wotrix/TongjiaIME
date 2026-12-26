pub mod assoc;
pub mod deferred;
pub mod next_word;
pub mod punctuation;
mod recovery;
mod reselect;
mod continuation;
pub mod wubi;

pub use next_word::{
    NextWordPlan, NextWordPolicy, NextWordPredictor, NextWordReranker, NextWordResult,
    NextWordScorer,
};
pub use wubi::{WubiBundle, WubiQueryResult, WubiTable};

use deferred::{build_deferred_candidates, DeferredActionResult, DeferredState};
use punctuation::{classify_punctuation_in_context, classify_punctuation_with, PunctAction};
use smallvec::SmallVec;
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};
use tj_core::{
    AppDomain, Candidate, CandidateSource, EngineConfig, PathEvidence, PathStep, WordFlags,
};
use tj_decoder::{CandidatePager, DecodeCache, SentenceDecoder};
use tj_dict::TjDict;
use tj_filter::{
    nnlm_fusion::NnlmFusionPolicy, CandidateComposer, CandidateFilter, ComposeContext,
    ComposerPolicy,
};
use tj_lm::{GramLm, NeuralReranker, NnlmModel};
use tj_ranker::CandidateRanker;
use tj_userdb::UserDb;

/// 已定稿的一个作文片段（Composition 逐段定稿模型核心）
#[derive(Debug, Clone)]
pub struct CommittedSegment {
    pub raw_pinyin: String,
    pub text: String,
    pub steps: SmallVec<[PathStep; 6]>,
}

/// 引擎对外快照（供 TSF 行内预编辑、原生 Direct2D 候选窗与评测工具消费）
#[derive(Debug, Clone)]
pub struct SessionSnapshot {
    /// 已定稿前缀 + 当前音节分隔展示串（如 "今天" + "xing'qi'ji"）
    pub preedit_display: String,
    /// 已定稿的中文前缀
    pub confirmed_prefix: String,
    /// 当前剩余未定稿拼音（带音节撇号分隔，如 "jin'tian'xing'qi'ji"）
    pub active_pinyin_display: String,
    /// 原始未定稿输入串
    pub raw_active_input: String,
    /// 当前光标在 raw_active_input 中的字节位置
    pub cursor_pos: usize,
    /// 当前候选词列表
    pub candidates: Vec<Candidate>,
    /// 当前高亮索引
    pub highlighted: usize,
    /// 是否中文模式
    pub chinese_mode: bool,
    /// 是否中文标点模式
    pub chinese_punctuation: bool,
    /// 是否通用繁体输出模式（OpenCC s2t）
    pub traditional_mode: bool,
}

/// 按键动作结果
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyOutcome {
    /// 按键已由输入法消费，刷新候选窗与行内 Preedit
    Consumed,
    /// 触发文本上屏（整句或标点）
    Commit(String),
    /// 未消费，交回宿主应用处理
    PassThrough,
}

/// 顶层输入法会话引擎：封装完整「解码 → 排序 → 过滤 → 逐段作文定稿 → 用户学习」闭环
pub struct InputSession {
    dict: Arc<TjDict>,
    lm: Arc<GramLm>,
    neural: Option<Arc<NeuralReranker>>,
    nnlm: Option<Arc<NnlmModel>>,
    local_model: Option<Arc<tj_reranker::Model>>,
    local_frame: Option<tj_reranker::Frame>,
    local_page: usize,
    wubi: Option<Arc<WubiBundle>>,
    app_domain: AppDomain,
    userdb: Arc<RwLock<UserDb>>,
    pub config: EngineConfig,

    // 模式状态
    pub chinese_mode: bool,
    pub chinese_punctuation: bool,

    // Composition 状态
    confirmed: Vec<CommittedSegment>,
    raw_input: String,
    cursor: usize,
    candidates: Vec<Candidate>,
    wubi_exact_count: usize,
    pager: Option<CandidatePager>,
    highlighted: usize,

    // 跨 Commit 上下文（记录最近上屏的汉字与最后一个字符，用于上下文预测与数字后半角标点）
    context_before: String,
    last_committed_char: Option<char>,
    undo_commit_id: Option<u64>,
    /// 能接续合词的提交。标点结束输入时允许撤销，但不能继续合词。
    pair_commit_id: Option<u64>,
    quote_open_double: bool,
    quote_open_single: bool,
    /// 会话级前缀增量解码缓存（跨键复用稳定词边与 LM 查表，结果与冷解码 100% 等价）
    decode_cache: DecodeCache,
    /// 免切换延迟转换状态（支持连按触发键切词、按 Esc 一键还原原文）
    deferred: DeferredState,
    last_choice: Option<reselect::LastChoice>,
    continuation: Option<continuation::Preview>,
}

impl InputSession {
    pub fn new(dict: Arc<TjDict>, lm: Arc<GramLm>, userdb: UserDb, config: EngineConfig) -> Self {
        Self::new_shared(dict, lm, Arc::new(RwLock::new(userdb)), config)
    }

    /// 跨窗口共享同一份实时 UserDb（在一个软件造词「吴桐」，切到另一软件打 wt 零延迟立即可见！）
    pub fn new_shared(
        dict: Arc<TjDict>,
        lm: Arc<GramLm>,
        userdb: Arc<RwLock<UserDb>>,
        config: EngineConfig,
    ) -> Self {
        Self {
            dict,
            lm,
            neural: None,
            nnlm: None,
            local_model: None,
            local_frame: None,
            local_page: 0,
            wubi: None,
            app_domain: AppDomain::General,
            userdb,
            config,
            chinese_mode: true,
            chinese_punctuation: true,
            confirmed: Vec::new(),
            raw_input: String::new(),
            cursor: 0,
            candidates: Vec::new(),
            wubi_exact_count: 0,
            pager: None,
            highlighted: 0,
            context_before: String::new(),
            last_committed_char: None,
            undo_commit_id: None,
            pair_commit_id: None,
            quote_open_double: false,
            quote_open_single: false,
            decode_cache: DecodeCache::new(),
            deferred: DeferredState::default(),
            last_choice: None,
            continuation: None,
        }
    }

    /// 挂载可选本地离线神经候选重排器（零侵入，支持跨平台共享）
    pub fn with_neural(mut self, neural: Option<Arc<NeuralReranker>>) -> Self {
        self.neural = neural;
        self
    }

    /// 运行时动态设置/卸载神经重排器
    pub fn set_neural(&mut self, neural: Option<Arc<NeuralReranker>>) {
        self.neural = neural;
    }

    /// 挂载可选端侧 NNLM（用于上屏联想与慢路径重排）
    pub fn with_nnlm(mut self, nnlm: Option<Arc<NnlmModel>>) -> Self {
        self.nnlm = nnlm;
        self
    }

    pub fn set_nnlm(&mut self, nnlm: Option<Arc<NnlmModel>>) {
        self.nnlm = nnlm;
    }

    pub fn nnlm(&self) -> Option<&Arc<NnlmModel>> {
        self.nnlm.as_ref()
    }

    /// The host fixes the model at composition start. A zero page revokes consent.
    pub fn set_local_ranker(&mut self, model: Option<Arc<tj_reranker::Model>>, page: usize) {
        self.local_model = model;
        self.local_page = page;
        self.local_frame = None;
    }

    pub fn selection_event(&self, index: usize) -> Option<tj_reranker::Event> {
        self.local_frame.as_ref()?.event(&self.candidates, index)
    }

    pub fn undo_id(&self) -> Option<u64> {
        self.undo_commit_id
    }

    fn rank_page(&mut self, slow: bool) -> bool {
        let previous = self.local_frame.take();
        if self.local_page == 0 || !self.confirmed.is_empty() || self.highlighted != 0
            || self.config.shuangpin.uses_table_bundle() {
            return false;
        }
        let frame = tj_reranker::Frame::capture(
            &self.candidates, &self.raw_input, &self.context_before, self.app_domain,
            &self.read_userdb(), self.local_page, slow,
        );
        let Some(mut frame) = frame else { return false };
        if let (true, Some(previous)) = (slow, previous) {
            frame.remember_initial(previous);
        }
        let changed = self.local_model.as_ref().is_some_and(|model|
            frame.apply(&mut self.candidates, model));
        self.local_frame = Some(frame);
        changed
    }

    /// 设置当前前台应用场景（General / Chat / Code），影响 NNLM 联想与融合权重。
    pub fn set_app_domain(&mut self, domain: AppDomain) {
        if self.app_domain != domain {
            self.pair_commit_id = None;
            self.app_domain = domain;
        }
    }

    pub fn app_domain(&self) -> AppDomain {
        self.app_domain
    }

    /// 挂载 CyIME 同款五笔 86/98 码表包
    pub fn with_wubi(mut self, wubi: Option<Arc<WubiBundle>>) -> Self {
        self.wubi = wubi;
        self
    }

    /// 运行时动态设置/卸载五笔码表包
    pub fn set_wubi(&mut self, wubi: Option<Arc<WubiBundle>>) {
        self.wubi = wubi;
    }

    /// 清洗宿主回读的 `context_before`：
    /// 1. 剔除 BOM (`\u{FEFF}`)、零宽字符 (`\u{200B}..=\u{200D}`, `\u{2060}`) 与控制字符；
    /// 2. 剔除宿主偶然读回的未提交带撇号拼音残片（如 `'e'dian'ying`、`ian'ying  这里` 中的残片），
    ///    防止预编辑残影污染 `.gram` 与神经重排，同时保留正常中文、标点与数字/英文（如 `3.14`）。
    fn sanitize_context_before(raw: &str) -> String {
        if raw.is_empty() {
            return String::new();
        }
        // 光标所在行或单元格之前的内容不应与当前词拼成搭配。
        let filtered: String = raw
            .rsplit(['\r', '\n', '\t'])
            .next()
            .unwrap_or_default()
            .chars()
            .filter(|&c| {
                !c.is_control()
                    && !matches!(c, '\u{FEFF}' | '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{2060}')
            })
            .collect();
        if !filtered.contains('\'') {
            return filtered;
        }
        // 按字节扫描由 ASCII 小写字母和 `'` 组成的带撇号预编辑拼音残片并移除（保留正常英文缩写如 don't？
        // 拼音残片特征：含 `'` 且要么以 `'` 开头（`'e'dian'ying`），要么含 >=2 个 `'`，要么 `'` 右侧为 >=2 字母拼音段）
        let mut out = String::with_capacity(filtered.len());
        let bytes = filtered.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            let b = bytes[i];
            if b.is_ascii_lowercase() || b == b'\'' {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_lowercase() || bytes[i] == b'\'') {
                    i += 1;
                }
                let seg = &filtered[start..i];
                let apos_cnt = seg.bytes().filter(|&x| x == b'\'').count();
                let is_dirty_pinyin = apos_cnt >= 2
                    || (apos_cnt == 1
                        && (seg.starts_with('\'')
                            || seg.ends_with('\'')
                            || seg
                                .split('\'')
                                .nth(1)
                                .is_some_and(|rhs| rhs.len() >= 2 && rhs != "ve" && rhs != "re" && rhs != "ll")));
                if !is_dirty_pinyin {
                    out.push_str(seg);
                }
            } else {
                let ch = filtered[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
        }
        out.trim_start().to_string()
    }

    /// 用户词库发生置顶 / 取消置顶 / 遗忘 / 屏蔽变更后，原地重算当前未定稿候选（绝不丢失已定稿的前半句！）
    pub fn refresh_candidates_in_place(&mut self) {
        if !self.raw_input.is_empty() {
            self.refresh_candidates();
        }
    }


    /// 离线评测/调试用无状态单次查询接口（不污染用户词库和上下文）
    pub fn query_once(&self, raw_input: &str, context_before: &str) -> Vec<Candidate> {
        self.query_once_inner(raw_input, context_before, None)
    }

    /// 真实逐键输入用增量查询接口（复用会话级 `DecodeCache` 前缀词边与 LM 缓存，与 `query_once` 100% 行为等价）
    pub fn query_once_cached(&mut self, raw_input: &str, context_before: &str) -> Vec<Candidate> {
        let mut cache = std::mem::take(&mut self.decode_cache);
        let out = self.query_once_inner(raw_input, context_before, Some(&mut cache));
        self.decode_cache = cache;
        out
    }

    fn query_once_inner(
        &self,
        raw_input: &str,
        context_before: &str,
        cache: Option<&mut DecodeCache>,
    ) -> Vec<Candidate> {
        // 显式反引号辅助码筛字（如 li`m / li`mz / ming`ry）：
        // 兼容全拼与所有双拼方案，不含反引号时零开销跳过，选字上屏不把尾码写入学习库。
        if let Some((py_part, aux_part)) = raw_input.split_once('`') {
            if !py_part.is_empty()
                && aux_part.len() <= 6
                && aux_part.bytes().all(|b| b.is_ascii_lowercase())
            {
                return self.eval_aux_filtered_candidates(
                    py_part,
                    aux_part,
                    raw_input,
                    context_before,
                );
            }
        }

        // 明确格式输入（邮箱 @、网址协议 http:/https:、域名/扩展名 .）微秒级短路返回，兼容全拼与双拼模式
        if self.config.enable_smart_format {
            if let Some(mut fmt_cands) =
                tj_filter::format::eval_smart_format(raw_input, raw_input.len())
            {
                // 若命中用户已记住的个人邮箱/网址，自动置顶排在通用猜测最前面
                let udb = self.read_userdb();
                let personal_hits = udb.lookup_personal_prefix(raw_input, 2);
                for ent in personal_hits.into_iter().rev() {
                    if udb.is_blocked(raw_input, &ent.value) {
                        continue;
                    }
                    if let Some(pos) = fmt_cands.iter().position(|c| c.text == ent.value) {
                        let item = fmt_cands.remove(pos);
                        fmt_cands.insert(0, item);
                    } else {
                        fmt_cands.insert(
                            0,
                            make_personal_candidate(
                                &ent.value,
                                ent.kind.label(),
                                raw_input.len() as u16,
                            ),
                        );
                    }
                }
                return fmt_cands;
            }
        }

        // 纯离线快捷翻译模式（零联网、零隐私风险）：
        // - 形码/双拼方案仅支持显式 `fy'` 前缀，防止截胡仓颉 5 码或双拼词；全拼支持 `fy'` / `fy...`
        if self.config.enable_offline_translate
            && (!self.config.shuangpin.uses_table_bundle()
                && !self.config.shuangpin.is_shuangpin()
                || raw_input.starts_with("fy'"))
        {
            if let Some(fy_cands) = self.eval_offline_translate(raw_input, context_before) {
                return fy_cands;
            }
        }

        // 形码（五笔 86/98/06、仓颉三/五/六代）与小鹤音形引擎路径
        if self.config.shuangpin.uses_table_bundle() {
            if let Some(table) = self
                .wubi
                .as_ref()
                .and_then(|b| b.table_for(self.config.shuangpin))
            {
                let (cands, _exact) =
                    self.query_table_scheme_inner(table, raw_input, context_before, cache);
                return cands;
            }
        }

        let udb = self.read_userdb();
        self.pinyin_candidates(raw_input, context_before, &udb, cache)
    }

    /// 全拼、双拼与五笔拼音混输共用一条解码和首屏排序链。
    fn pinyin_candidates(
        &self,
        raw_input: &str,
        context_before: &str,
        udb: &UserDb,
        cache: Option<&mut DecodeCache>,
    ) -> Vec<Candidate> {
        // 双拼 / 小鹤音形方案：将纯小写双拼实时展开为带撇号全拼，解码后再把候选边界精确映射回原始按键坐标
        let sp_expanded = if self.config.shuangpin.is_shuangpin()
            || self.config.shuangpin.is_yinxing()
        {
            tj_core::shuangpin::expand_shuangpin(self.config.shuangpin, raw_input)
        } else {
            None
        };
        let decode_input: &str = sp_expanded
            .as_ref()
            .map(|sp| sp.full_pinyin.as_str())
            .unwrap_or(raw_input);

        let clean_ctx = Self::sanitize_context_before(context_before);
        let context_before = clean_ctx.as_str();

        let decoded = match cache {
            Some(c) => SentenceDecoder::decode_with_cache(
                decode_input,
                context_before,
                &self.dict,
                &self.lm,
                udb,
                &self.config,
                c,
            ),
            None => SentenceDecoder::decode(
                decode_input,
                context_before,
                &self.dict,
                &self.lm,
                udb,
                &self.config,
            ),
        };
        let compose_ctx = ComposeContext {
            raw_user_input: raw_input,
            decode_input,
            clean_input: &decoded.clean_input,
            has_exact_full_cover: decoded.has_exact_full_cover,
            shuangpin_expanded: sp_expanded.is_some(),
            context_before,
            neural: self.neural.as_deref(),
        };
        let mut out = CandidateComposer::compose(
            decoded.candidates,
            &compose_ctx,
            &self.dict,
            udb,
            &self.config,
            &ComposerPolicy::default(),
        );
        if self.config.shuangpin == tj_core::ShuangpinScheme::Full
            && (8..=18).contains(&raw_input.len()) && raw_input.bytes().all(|c| c.is_ascii_lowercase())
            && out.first().is_some_and(|c| c.source == CandidateSource::Sentence
                && c.steps.len() >= 2 && c.evidence.edits.total_typos() == 0
                && c.evidence.lm_score <= -17.0)
        {
            self.prune_repeated_splits(raw_input, context_before, udb, &mut out);
        }
        self.filter_split_variants(raw_input, udb, &mut out);
        self.recover_sentence(raw_input, context_before, udb, &mut out);
        self.recover_transposed_idiom(raw_input, &decoded.clean_input, context_before, udb, &mut out);
        self.recover_fragmented_word(raw_input, udb, &mut out);
        self.recover_single_key(raw_input, context_before, udb, &mut out);
        if self.config.shuangpin == tj_core::ShuangpinScheme::Full && context_before.is_empty() {
            Self::prefer_repeated_word(raw_input, udb, &mut out);
        }
        tj_filter::finalize_pinyin(&mut out, &compose_ctx, &self.config, &self.lm, udb);
        if let Some(sp) = sp_expanded {
            for c in &mut out {
                c.start = sp.map_clean_pos(c.start as usize) as u16;
                c.end = sp.map_clean_pos(c.end as usize) as u16;
                for s in &mut c.steps {
                    s.start = sp.map_clean_pos(s.start as usize) as u16;
                    s.end = sp.map_clean_pos(s.end as usize) as u16;
                }
            }
        }

        out
    }

    // 拼写尚未结束时也检查“单字 + 同一词段”的低分变体。若出现可信词干，
    // 只确认它确实消费的字母，尾声母仍留在组合区。
    fn prune_repeated_splits(&self, raw: &str, ctx: &str, db: &UserDb, out: &mut Vec<Candidate>) {
        let weak = |c: &Candidate| {
            c.source == CandidateSource::Sentence && c.is_full_coverage(raw.len())
                && c.steps.len() >= 2 && c.steps[0].word.chars().count() == 1
                && c.steps[1].word.chars().count() >= 2
                && c.text.chars().count() <= 6 && c.evidence.edits.english_segments == 0
                // 邻键纠错和漏键补全已通过独立证据竞争，不按重名片段判定。
                && c.evidence.edits.total_typos() == 0
                && c.evidence.lm_score <= -18.0
                && (c.evidence.neural_raw == 0.0 || c.evidence.neural_raw <= -5.0)
                && !tj_filter::nnlm_fusion::is_protected_candidate(c)
                && db.unigram_boost(raw, &c.text) == 0.0
        };
        let Some(a) = out.iter().take(5).find(|c| weak(c)) else { return };
        let split = (a.steps[0].end, a.steps[1].end);
        let repeated = out.iter().take(8).any(|c| weak(c)
            && (c.steps[0].end, c.steps[1].end) == split
            && c.steps[0].word != a.steps[0].word && c.steps[1].word == a.steps[1].word);
        if !repeated || !db.pins_for(raw).is_empty() { return; }
        let word = a.steps[1].word.clone();
        let remove = |c: &Candidate| weak(c) && (c.steps[0].end, c.steps[1].end) == split
            && c.steps[1].word == word;
        let stem = ["sh", "s", "d", "l", "m", "b"].iter().find_map(|s| raw.strip_suffix(s));
        if let Some(stem) = stem.filter(|s| (8..=16).contains(&s.len())
            && s.ends_with(['a', 'e', 'i', 'o', 'u', 'n', 'g'])
            && self.config.typo_enabled()
            && out.first().is_some_and(|c| c.evidence.lm_score <= -18.0 && c.steps.len() >= 3
                && !tj_filter::nnlm_fusion::is_protected_candidate(c))) {
            // 只做一次无缓存的短串检查。词干必须以完整韵母结束，不再进入本分支。
            if let Some(mut head) = self.pinyin_candidates(stem, ctx, db, None).into_iter().next()
                .filter(|c| c.source == CandidateSource::Sentence && c.is_full_coverage(stem.len())
                    && c.steps.len() == 1 && c.steps[0].freq >= 1000 && c.text.chars().count() == 4
                    && c.evidence.edits.total_typos() == 1 && !db.is_blocked(raw, &c.text)
                    && !db.is_blocked(stem, &c.text))
            {
                head.source = CandidateSource::PrefixPhrase;
                out.retain(|c| c.text != head.text && (!remove(c) &&
                    !(c.source == CandidateSource::Sentence && c.is_full_coverage(raw.len())
                    && c.steps.len() >= 3 && c.evidence.lm_score <= -20.0
                    && !tj_filter::nnlm_fusion::is_protected_candidate(c)
                    && db.unigram_boost(raw, &c.text) == 0.0)));
                out.insert(0, head);
                return;
            }
        }
        if out.iter().any(|c| !remove(c)) {
            out.retain(|c| !remove(c));
        }
    }

    // 一个高置信的纠错整词领先时，丢弃“单字 + 相同的弱拼接尾串”。
    // 用首音节的真实候选补齐选择空间，保留可逐段定稿的边界。
    fn filter_split_variants(&self, raw: &str, db: &UserDb, out: &mut Vec<Candidate>) {
        let Some(top) = out.first() else { return };
        if self.config.shuangpin != tj_core::ShuangpinScheme::Full
            || raw.len() < 8 || !raw.bytes().all(|c| c.is_ascii_lowercase())
            || !top.is_full_coverage(raw.len()) || top.source != CandidateSource::Sentence
            || top.steps.len() != 1 || top.steps[0].freq < 1_000
            || top.evidence.edits.total_typos() != 1 || top.text.chars().count() < 4
        {
            return;
        }
        let best = top.score();
        let best_lm = top.evidence.lm_score;
        let weak_tail = |c: &Candidate| {
            c.source == CandidateSource::Sentence && c.is_full_coverage(raw.len())
                && c.steps.len() >= 3 && !c.text.is_empty() && c.steps[0].word.chars().count() == 1
                && c.steps.last().is_some_and(|s| s.word.chars().count() == 1)
                && c.evidence.edits.english_segments == 0 && best - c.score() >= 5.0
                && c.evidence.lm_score <= -18.0 && best_lm - c.evidence.lm_score >= 8.0
                && !c.flags.contains(WordFlags::PINNED) && !c.flags.contains(WordFlags::USER)
                && c.evidence.personal_delta <= 0.0 && db.pin_slot(raw, &c.text).is_none()
                && db.unigram_boost(raw, &c.text) == 0.0
        };
        fn suffix(text: &str) -> &str {
            let mut chars = text.chars();
            chars.next();
            chars.as_str()
        }
        let mut suffixes = std::collections::HashMap::new();
        for c in out.iter().filter(|c| weak_tail(c)) {
            *suffixes.entry(suffix(&c.text).to_owned()).or_insert(0usize) += 1;
        }
        if !suffixes.values().any(|&count| count >= 2) {
            return;
        }
        let old_len = out.len();
        out.retain(|c| !weak_tail(c)
            || suffixes.get(suffix(&c.text)).copied().unwrap_or(0) < 2);
        let mut pager = CandidatePager::new(raw, out, &self.dict, &self.config);
        let mut batch = pager.next_batch(&self.dict, db, old_len - out.len());
        if self.config.traditional_mode {
            CandidateFilter::convert_traditional_in_place(&mut batch);
        }
        for c in batch {
            if !out.iter().any(|old| old.text == c.text) {
                out.push(c);
            }
        }
    }

    // 翻译和原文直出没有待选的拼音片段，不能按首字母再补一页汉字。
    fn closed_candidate_list(&self) -> bool {
        if self.is_reselecting() || self.is_continuing() { return true }
        self.candidates.first().is_some_and(|c| {
            (self.raw_input.starts_with("fy")
                && c.comment.as_deref().is_some_and(|s| s.starts_with("译 · ")))
                || (self.raw_input.len() >= 4 && c.source == CandidateSource::English
                    && c.text.eq_ignore_ascii_case(&self.raw_input)
                    && !self.config.shuangpin.is_shuangpin()
                    && !self.config.shuangpin.is_yinxing()
                    && !self.candidates.iter().any(|x| x.source == CandidateSource::Sentence
                        && x.evidence.edits.is_clean() && x.is_full_coverage(self.raw_input.len())))
        })
    }

    /// 是否还有更多候选可按需动态分页拉取（支持全拼与双拼长句翻页，最高放宽至 48 字母）
    pub fn has_more_candidates(&self) -> bool {
        if self.raw_input.is_empty() || self.closed_candidate_list()
            || self.raw_input.len() >= 48
            || self.config.shuangpin.is_shape_code()
            || self.candidates.is_empty()
        {
            return false;
        }
        match &self.pager {
            Some(p) => p.has_more(),
            None => true,
        }
    }

    /// 滚动触底时动态流式拉取下一批 `batch_size` 个候选（K 路归并微秒级，支持双拼展开回映）
    pub fn load_more_candidates(&mut self, batch_size: usize) -> usize {
        if batch_size == 0 || self.closed_candidate_list()
            || self.raw_input.is_empty()
            || self.candidates.is_empty()
            || self.config.shuangpin.is_shape_code()
        {
            return 0;
        }
        let sp_expanded = if self.config.shuangpin.is_shuangpin()
            || self.config.shuangpin.is_yinxing()
        {
            tj_core::shuangpin::expand_shuangpin(self.config.shuangpin, &self.raw_input)
        } else {
            None
        };
        let pager_input = sp_expanded
            .as_ref()
            .map(|sp| sp.full_pinyin.as_str())
            .unwrap_or(&self.raw_input);
        if self.pager.is_none() {
            self.pager = Some(CandidatePager::new(
                pager_input,
                &self.candidates,
                &self.dict,
                &self.config,
            ));
        }
        let udb = self.userdb.read().unwrap_or_else(|e| e.into_inner());
        let mut batch = self
            .pager
            .as_mut()
            .map(|p| p.next_batch(&self.dict, &udb, batch_size))
            .unwrap_or_default();
        drop(udb);

        if let Some(ref sp) = sp_expanded {
            for c in &mut batch {
                c.start = sp.map_clean_pos(c.start as usize) as u16;
                c.end = sp.map_clean_pos(c.end as usize) as u16;
                for st in &mut c.steps {
                    st.start = sp.map_clean_pos(st.start as usize) as u16;
                    st.end = sp.map_clean_pos(st.end as usize) as u16;
                }
            }
        }

        if batch.is_empty() {
            return 0;
        }
        if self.config.traditional_mode {
            CandidateFilter::convert_traditional_in_place(&mut batch);
            let existing: std::collections::HashSet<String> =
                self.candidates.iter().map(|c| c.text.clone()).collect();
            batch.retain(|c| !existing.contains(&c.text));
        }
        let added = batch.len();
        self.candidates.extend(batch);
        added
    }

    /// 紧凑候选的分页只限制展示，不截断原始列表或改变展开态编号。
    pub fn compact_page_size(&self, limit: usize) -> usize {
        if self.is_reselecting() || self.is_continuing() || self.is_deferred_active() {
            return limit.max(1);
        }
        tj_filter::compact_page_size(&self.candidates, &self.raw_input, &self.config, limit)
    }

    /// 轻量只读访问当前候选列表（供服务层导航时零克隆读取！）
    pub fn candidates(&self) -> &[Candidate] {
        &self.candidates
    }

    /// 让标点提交与宿主当前高亮的候选保持一致。
    pub fn set_highlighted(&mut self, index: usize) {
        self.highlighted = if index < self.candidates.len() { index } else { 0 };
    }

    pub fn is_composing(&self) -> bool {
        !self.raw_input.is_empty() || !self.confirmed.is_empty() || self.is_reselecting()
    }

    pub fn context_before(&self) -> &str {
        &self.context_before
    }

    /// 上屏后智能联想：优先用户历史二元搭配 + 高频口语/办公续接 + 常驻 8×448 神经语境精排。
    /// 静态表无命中且处于非代码场景时，克制复用 `.gram` 实证共现 + 8×448 自由句续写（仅保留词语，宁缺毋滥）。
    /// 传空串时自动基于当前会话最近上屏的 `context_before` 预测下一词（全平台共享）。
    pub fn predict_next_words(&self, prev_text: &str, limit: usize) -> Vec<String> {
        if limit == 0 {
            return Vec::new();
        }
        let target = if prev_text.trim().is_empty() {
            self.context_before.as_str()
        } else {
            prev_text
        };
        if target.trim().is_empty() {
            return Vec::new();
        }
        let udb = self.userdb();
        let mut out = if let Some(neural) = self.neural.as_deref().filter(|_| self.config.enable_neural_rerank) {
            let policy = NextWordPolicy {
                // 8×448 为逐字均值对数概率，过滤掉明显不通顺（< -6.5）的自由联想项
                min_nnlm_score: -6.5,
                ..NextWordPolicy::default()
            };
            NextWordPredictor::predict_with_scorer(
                target,
                &self.lm,
                &udb,
                self.config.traditional_mode,
                Some(neural),
                self.app_domain,
                limit,
                policy,
            )
        } else if let Some(nnlm) = self.nnlm.as_deref() {
            NextWordPredictor::predict(
                target,
                &self.lm,
                &udb,
                self.config.traditional_mode,
                Some(nnlm),
                self.app_domain,
                limit,
            )
        } else {
            assoc::predict_next_words(
                target,
                &self.lm,
                &udb,
                self.config.traditional_mode,
                limit,
            )
        };
        drop(udb);
        // 自由长句静态联想池未命中时（且非代码编辑器），复用 9500 万语料 .gram + 8×448 续词补齐克制词项
        if out.is_empty() && self.app_domain != AppDomain::Code {
            out = self
                .continuation_words(target, false)
                .into_iter()
                .filter(|w| w.chars().any(tj_core::is_common_han))
                .take(limit)
                .collect();
        }
        out
    }

    /// 当前有效前文 = 跨 Commit 前文 + 本次作文已定稿前缀（繁体模式下用 steps 原简体以匹配 LM/NNLM）。
    pub fn effective_context(&self) -> String {
        let mut effective_ctx = self.context_before.clone();
        for seg in &self.confirmed {
            if self.config.traditional_mode && !seg.steps.is_empty() {
                for s in &seg.steps {
                    effective_ctx.push_str(&s.word);
                }
            } else {
                effective_ctx.push_str(&seg.text);
            }
        }
        effective_ctx
    }

    /// 后台只比较尚未翻到的下一页。只要用户移动过高亮、打开过分页或分段确认，立即放弃。
    fn slow_range(&self, visible: usize) -> Option<std::ops::Range<usize>> {
        if visible == 0 || self.highlighted != 0 || self.pager.is_some()
            || !self.confirmed.is_empty() || self.raw_input.is_empty()
            || self.config.shuangpin.uses_table_bundle()
        {
            return None;
        }
        let end = self.candidates.len().min(visible + 8);
        let eligible = |c: &Candidate| {
            c.is_full_coverage(self.raw_input.len()) && c.evidence.edits.is_clean()
                && c.source == CandidateSource::Sentence
                && !tj_filter::nnlm_fusion::is_protected_candidate(c)
                && c.text.chars().count() >= 2 && c.text.chars().all(tj_core::is_common_han)
        };
        let close = |a: &Candidate, b: &Candidate| {
            eligible(a) && eligible(b) && a.text.chars().count() == b.text.chars().count()
                && (a.score() - b.score()).abs() <= 2.0
        };
        let pairs = self.candidates.get(visible..end)?.windows(2);
        let mut indices = pairs.enumerate().filter_map(|(i, p)| close(&p[0], &p[1]).then_some(i));
        let start = visible + indices.next()?;
        let mut stop = start + 2;
        for idx in indices {
            if visible + idx != stop - 1 { break; }
            stop += 1;
        }
        Some(start..stop)
    }

    pub fn slow_candidates(&self, visible: usize) -> &[Candidate] {
        self.slow_range(visible).map_or(&[], |r| &self.candidates[r])
    }

    /// 分数仅能令近分的相邻两词互换一次，不更改首屏学习快照或候选分值。
    pub fn apply_slow_neighbors(&mut self, visible: usize, names: &[String], scores: &[Option<f32>]) -> bool {
        let Some(range) = self.slow_range(visible) else { return false };
        let tail = &mut self.candidates[range];
        if tail.len() != scores.len() || tail.iter().map(|c| &c.text).ne(names)
            || scores.iter().any(|s| s.is_none_or(|v| !v.is_finite()))
        {
            return false;
        }
        let mut changed = false;
        let mut i = 1;
        while i < tail.len() {
            if let (Some(a), Some(b)) = (scores[i - 1], scores[i]) {
                if b - a >= 1.0 {
                    tail.swap(i - 1, i);
                    changed = true;
                    i += 1;
                }
            }
            i += 1;
        }
        changed
    }

    /// 将异步慢路径 NNLM 分数融合进当前候选。仅当用户未手动移动高亮（`highlighted == 0`）时
    /// 才允许重排尾部，且 `protect_top1` 保证首候选绝不异步替换，避免幽灵上屏。
    pub fn apply_nnlm_fusion(
        &mut self,
        scores: &[Option<f32>],
        policy: NnlmFusionPolicy,
    ) -> bool {
        if self.highlighted != 0
            || self.candidates.len() < 2
            || scores.len() != self.candidates.len()
        {
            return false;
        }
        let changed = tj_filter::nnlm_fusion::apply_linear_fusion(
            &mut self.candidates,
            scores,
            self.app_domain,
            policy,
        );
        let changed = self.rank_page(true) || changed;
        if changed {
            self.pager = None;
        }
        changed
    }

    pub fn set_context_before(&mut self, ctx: &str) {
        let cleaned = Self::sanitize_context_before(ctx);
        // 宿主回读长度不固定，本地最多保留 16 字。重合部分须一致，词库再核对完整上屏词。
        if cleaned.is_empty()
            || !(cleaned.ends_with(&self.context_before) || self.context_before.ends_with(&cleaned))
        {
            self.pair_commit_id = None;
        }
        self.last_committed_char = cleaned.chars().last();
        self.context_before = cleaned;
    }

    /// 输入目标已改变，新输入框中的退格和选词都不能沿用旧窗口的记录。
    pub fn reset_input_context(&mut self) {
        if self.is_reselecting() || self.is_continuing() { self.clear_composition(); }
        self.last_choice = None;
        self.deferred.clear();
        self.undo_commit_id = None;
        self.pair_commit_id = None;
        self.context_before.clear();
        self.last_committed_char = None;
        self.quote_open_double = false;
        self.quote_open_single = false;
    }

    pub fn has_exact_english_word(&self, lower: &str) -> bool {
        self.dict.lookup_english_exact(lower).is_some()
    }

    /// 免切换延迟转换：将刚直通输入的连续缓冲区转成中文候选（自动保护代码/URL/邮箱/英文词）
    pub fn deferred_convert(&mut self, raw: &str) -> Option<DeferredActionResult> {
        // 直通输入不经过普通拼音首键，转换时按需异步恢复闲置模型。
        if self.config.enable_neural_rerank && !raw.trim().is_empty() {
            if let Some(model) = &self.neural {
                model.warm_after_idle();
            }
        }
        let candidates = build_deferred_candidates(self, raw);
        if candidates.is_empty() {
            self.deferred.clear();
            return None;
        }
        let replacement = candidates[0].clone();
        let total = candidates.len();
        self.deferred = DeferredState {
            original: raw.to_string(),
            previous_context: self.context_before.clone(),
            candidates,
            current_idx: 0,
        };
        self.last_committed_char = replacement.chars().last();
        self.context_before.push_str(&replacement);
        self.context_before = last_n_chars(&self.context_before, 16).to_string();
        Some(DeferredActionResult {
            expected: raw.to_string(),
            replacement,
            index: 0,
            total,
            reverted: false,
        })
    }

    /// 免切换延迟转换：连按触发键原地循环切换到下一个候选
    pub fn deferred_cycle(&mut self) -> Option<DeferredActionResult> {
        if !self.deferred.is_active() || self.deferred.candidates.len() <= 1 {
            return None;
        }
        let prev = self.deferred.candidates[self.deferred.current_idx].clone();
        let next_idx = (self.deferred.current_idx + 1) % self.deferred.candidates.len();
        self.deferred.current_idx = next_idx;
        let replacement = self.deferred.candidates[next_idx].clone();
        let total = self.deferred.candidates.len();
        self.last_committed_char = replacement.chars().last();
        let mut updated = self.deferred.previous_context.clone();
        updated.push_str(&replacement);
        self.context_before = last_n_chars(&updated, 16).to_string();
        Some(DeferredActionResult {
            expected: prev,
            replacement,
            index: next_idx,
            total,
            reverted: false,
        })
    }

    /// 免切换延迟转换：按 Esc 一键原地还原回原始英文/拼音
    pub fn deferred_revert(&mut self) -> Option<DeferredActionResult> {
        if !self.deferred.is_active() {
            return None;
        }
        let expected = self.deferred.candidates[self.deferred.current_idx].clone();
        let replacement = self.deferred.original.clone();
        self.context_before = std::mem::take(&mut self.deferred.previous_context);
        self.deferred.clear();
        self.last_committed_char = replacement.chars().last();
        Some(DeferredActionResult {
            expected,
            replacement,
            index: 0,
            total: 0,
            reverted: true,
        })
    }

    pub fn clear_deferred(&mut self) {
        self.deferred.clear();
    }

    pub fn is_deferred_active(&self) -> bool {
        self.deferred.is_active()
    }

    pub fn userdb(&self) -> RwLockReadGuard<'_, UserDb> {
        self.read_userdb()
    }

    pub fn userdb_mut(&mut self) -> RwLockWriteGuard<'_, UserDb> {
        self.write_userdb()
    }

    #[inline]
    fn read_userdb(&self) -> RwLockReadGuard<'_, UserDb> {
        self.userdb.read().unwrap_or_else(|e| e.into_inner())
    }

    #[inline]
    fn write_userdb(&self) -> RwLockWriteGuard<'_, UserDb> {
        self.userdb.write().unwrap_or_else(|e| e.into_inner())
    }

    /// 输入单个可打印 ASCII 字符（核心交互入口，对齐微信输入法表层规则）
    pub fn handle_char(&mut self, ch: char, shift_held: bool) -> KeyOutcome {
        if self.is_continuing() {
            match ch {
                ' ' => return self.select_candidate(self.highlighted),
                '1'..='9' => return self.select_candidate(ch as usize - '1' as usize),
                _ => { self.cancel_continuation(); }
            }
        }
        if !self.is_composing() { self.last_choice = None; }
        if !self.chinese_mode {
            // 英文模式下所有字符与标点直接半角直通（打英文时句号自动输出半角 `.`）
            self.pair_commit_id = None;
            self.last_committed_char = Some(ch);
            self.context_before.push(ch);
            self.context_before = last_n_chars(&self.context_before, 16).to_string();
            return KeyOutcome::PassThrough;
        }

        // 0. 非组词态直接输入大写字母：默认原生直通不出候选窗（可在设置中开启 uppercase_enters_composition 进入混输）
        // 已在组词态中（如 woyongRust）仍允许大写字母进入中英混输。
        if !self.is_composing() && ch.is_ascii_uppercase() && !self.config.uppercase_enters_composition
        {
            self.pair_commit_id = None;
            self.last_committed_char = Some(ch);
            self.context_before.push(ch);
            self.context_before = last_n_chars(&self.context_before, 16).to_string();
            return KeyOutcome::PassThrough;
        }

        // 1. 字母、合法内部撇号、反引号辅助码引导符与微软双拼 `;`(ing 韵母位) 进入组合串
        let is_ms_ing_semi = self.config.shuangpin == tj_core::ShuangpinScheme::Microsoft
            && ch == ';'
            && self.is_composing()
            && self.cursor == self.raw_input.len()
            && self.raw_input.len() % 2 == 1
            && self
                .raw_input
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b == b';');
        let is_valid_apos = ch == '\''
            && self.cursor > 0
            && !self.raw_input.contains('`')
            && self.raw_input.as_bytes().get(self.cursor - 1) != Some(&b'\'')
            && self.raw_input.as_bytes().get(self.cursor) != Some(&b'\'');
        let is_valid_aux_tick = ch == '`'
            && self.is_composing()
            && self.cursor > 0
            && !self.config.shuangpin.is_shape_code()
            && !self.raw_input.contains('`')
            && self
                .raw_input
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b == b'\'' || b == b';');
        if ch.is_ascii_alphabetic() || is_valid_apos || is_ms_ing_semi || is_valid_aux_tick {
            let active_shape = self.config.shuangpin.is_shape_code()
                && self
                    .wubi
                    .as_ref()
                    .and_then(|b| b.table_for(self.config.shuangpin))
                    .is_some();
            let shape_max_len = self.config.shuangpin.max_table_code_len();

            // 形码满码顶字上屏（五笔第 5 码 / 仓颉第 6 码）：前 N 码已精确命中形码词时，按新字母自动提交首选并以新键起码
            if active_shape
                && ch.is_ascii_lowercase()
                && self.cursor == self.raw_input.len()
                && self.raw_input.len() == shape_max_len
                && self.wubi_exact_count > 0
                && !self.candidates.is_empty()
                && self.raw_input.bytes().all(|b| b.is_ascii_lowercase())
            {
                let idx = self.highlighted.min(self.candidates.len() - 1);
                let commit_outcome = self.select_candidate(idx);
                if let KeyOutcome::Commit(committed_text) = commit_outcome {
                    self.raw_input.push(ch);
                    self.cursor = self.raw_input.len();
                    self.refresh_candidates();
                    return KeyOutcome::Commit(committed_text);
                }
            }

            self.raw_input.insert(self.cursor, ch);
            self.cursor += 1;
            self.refresh_candidates();

            // 形码满码唯一自动上屏（开启形码拼音混输时，若恰好是标准拼音音节则暂不上屏供选择）
            if active_shape
                && self.config.wubi_auto_commit_unique
                && self.raw_input.len() == shape_max_len
                && self.wubi_exact_count == 1
                && !self.raw_input.contains('z')
                && !self.candidates.is_empty()
            {
                let is_ambiguous_pinyin = self.config.wubi_pinyin_mix
                    && tj_core::SyllableTable::global().is_normal_syllable(&self.raw_input);
                if !is_ambiguous_pinyin {
                    return self.select_candidate(0);
                }
            }

            return KeyOutcome::Consumed;
        }

        // 2. V 模式下允许运算字符、小数点与冒号进入组合（仅全拼，且不误伤 vscode/video 等 v 开头英文词）
        let active_v_mode = self.config.enable_v_mode
            && !self.config.shuangpin.is_shape_code()
            && !self.config.shuangpin.is_shuangpin()
            && self.raw_input.starts_with('v')
            && (self.raw_input.len() == 1
                || self
                    .raw_input
                    .as_bytes()
                    .get(1)
                    .is_some_and(|b| b.is_ascii_digit() || matches!(b, b'(' | b'-' | b'.')));
        if active_v_mode
            && (ch.is_ascii_digit()
                || matches!(ch, '+' | '-' | '*' | '/' | '(' | ')' | '.' | ':'))
        {
            self.raw_input.insert(self.cursor, ch);
            self.cursor += 1;
            self.refresh_candidates();
            return KeyOutcome::Consumed;
        }

        // 2.5 邮箱 / 网址格式组合态续输保护：
        // - 输入 `http:` / `https:` / `localhost:` 等允许 `:` 并入；
        // - 已经进入邮箱/域名/URL 串（含 `@` / `.` / `://`）时，放行 `0..=9` 及合法 URL/邮箱符号，
        //   彻底避免 `wotrix@163.com` 敲 `1` 误选 `wotrix@qq.com` 或 `https://a.com?q=1` 被标点截断！
        if self.is_composing() {
            let is_drive_prefix = self.raw_input.len() == 1
                && self.raw_input.as_bytes()[0].is_ascii_alphabetic();
            let in_proto_colon = ch == ':'
                && (self.raw_input.eq_ignore_ascii_case("http")
                    || self.raw_input.eq_ignore_ascii_case("https")
                    || self.raw_input.eq_ignore_ascii_case("ftp")
                    || self.raw_input.eq_ignore_ascii_case("ws")
                    || self.raw_input.eq_ignore_ascii_case("wss")
                    || self.raw_input.eq_ignore_ascii_case("file")
                    || self.raw_input.eq_ignore_ascii_case("ssh")
                    || self.raw_input.eq_ignore_ascii_case("mailto")
                    || self.raw_input.eq_ignore_ascii_case("git")
                    || self.raw_input.eq_ignore_ascii_case("localhost")
                    || is_drive_prefix);
            let is_url = self.raw_input.contains("://");
            let is_drive_path = self.raw_input.len() >= 2
                && self.raw_input.as_bytes()[0].is_ascii_alphabetic()
                && self.raw_input.as_bytes()[1] == b':';
            let in_format_str = (self.raw_input.contains('@')
                || self.raw_input.contains('.')
                || is_url
                || is_drive_path)
                && (ch.is_ascii_digit()
                    || matches!(ch, '-' | '_' | '+' | ':' | '/')
                    || (is_drive_path && ch == '\\')
                    || (is_url && matches!(ch, '?' | '&' | '=' | '#' | '%' | '~')));
            if in_proto_colon || in_format_str {
                self.raw_input.insert(self.cursor, ch);
                self.cursor += 1;
                self.refresh_candidates();
                return KeyOutcome::Consumed;
            }
        }

        // 3. 组合中按数字键 1-9：对应候选存在则选词；超出候选数则并入组合（如 gpt4 / nihao8）
        if self.is_composing() && ('1'..='9').contains(&ch) {
            let idx = (ch as usize) - ('1' as usize);
            if idx < self.candidates.len() {
                return self.select_candidate(idx);
            }
            self.raw_input.insert(self.cursor, ch);
            self.cursor += 1;
            self.refresh_candidates();
            return KeyOutcome::Consumed;
        }

        // 3.5 组合中按 `0`：绝不穿透写入宿主文档；若已在英数混输/编号串中则并入，否则静默消费
        if self.is_composing() && ch == '0' {
            if self.raw_input.bytes().any(|b| b.is_ascii_digit() || b.is_ascii_uppercase()) {
                self.raw_input.insert(self.cursor, ch);
                self.cursor += 1;
                self.refresh_candidates();
            }
            return KeyOutcome::Consumed;
        }

        // 4. 组合中按空格：提交当前高亮候选（支持逐段定稿！）
        if self.is_composing() && ch == ' ' {
            if !self.candidates.is_empty() {
                let idx = self.highlighted.min(self.candidates.len() - 1);
                return self.select_candidate(idx);
            }
            return self.commit_raw_input();
        }

        // 4.5 以词定字（组合态按 `[` 选高亮词首字，按 `]` 选高亮词末字；非多字中文词则退回标点）
        if self.is_composing() && (ch == '[' || ch == ']') && !self.candidates.is_empty() {
            let idx = self.highlighted.min(self.candidates.len() - 1);
            if let Some(outcome) = self.select_candidate_char(idx, ch == '[') {
                return outcome;
            }
        }

        // 5. 标点分类处理（区分提交型 ,?! 与组合型 . 以及数字后半角 3.14 / 12:30）
        if ch.is_ascii_punctuation() {
            if self.is_composing() {
                let mut action = classify_punctuation_with(
                    ch,
                    shift_held,
                    true,
                    self.last_committed_char,
                    self.config.auto_number_punct,
                    self.config.slash_to_dunhao,
                );
                // 组合态按 `.`：纯中文词句应直接提交中文句号 `。`，
                // 仅在英文词/域名/URL/含数字或符号前缀下才并入组合触发域名或扩展名补全！
                if ch == '.' && matches!(action, PunctAction::MergeIntoComposition) {
                    let top_is_english = self.candidates.first().is_some_and(|c| {
                        c.source == CandidateSource::English
                            || (c.text.is_ascii()
                                && c.text.bytes().any(|b| b.is_ascii_alphabetic()))
                    });
                    let raw_is_format_or_en = self.raw_input.eq_ignore_ascii_case("www")
                        || self.raw_input.bytes().any(|b| {
                            b.is_ascii_uppercase()
                                || b.is_ascii_digit()
                                || matches!(b, b'@' | b'.' | b':' | b'/' | b'_' | b'-')
                        });
                    if !top_is_english && !raw_is_format_or_en {
                        action = PunctAction::CommitWith("。");
                    }
                }
                match action {
                    PunctAction::MergeIntoComposition => {
                        self.raw_input.insert(self.cursor, ch);
                        self.cursor += 1;
                        self.refresh_candidates();
                        return KeyOutcome::Consumed;
                    }
                    PunctAction::CommitWith(p) => {
                        let mapped = self.resolve_punct_str(p);
                        let (mut text, commit_id) = self.finalize_all_with_learning();
                        text.push_str(&mapped);
                        let out = self.maybe_pangu_format(&text);
                        self.record_and_reset_commit(&text);
                        self.undo_commit_id = commit_id;
                        return KeyOutcome::Commit(out);
                    }
                    PunctAction::Direct(p) => {
                        let (mut text, commit_id) = self.finalize_all_with_learning();
                        text.push_str(p);
                        let out = self.maybe_pangu_format(&text);
                        self.record_and_reset_commit(&text);
                        self.undo_commit_id = commit_id;
                        return KeyOutcome::Commit(out);
                    }
                    PunctAction::DirectChar => {
                        let (mut text, commit_id) = self.finalize_all_with_learning();
                        text.push(ch);
                        let out = self.maybe_pangu_format(&text);
                        self.record_and_reset_commit(&text);
                        self.undo_commit_id = commit_id;
                        return KeyOutcome::Commit(out);
                    }
                }
            } else {
                return self.handle_bare_punctuation(ch);
            }
        }

        // 非组合态数字/其他字符直通，同时记录 last_committed_char 与 context_before（支持 3.14 / 12:30 / foo . 自动半角！）
        self.pair_commit_id = None;
        self.last_committed_char = Some(ch);
        self.context_before.push(ch);
        self.context_before = last_n_chars(&self.context_before, 16).to_string();
        KeyOutcome::PassThrough
    }

    fn handle_bare_punctuation(&mut self, ch: char) -> KeyOutcome {
        self.pair_commit_id = None;
        if !self.chinese_punctuation {
            self.last_committed_char = Some(ch);
            self.context_before.push(ch);
            self.context_before = last_n_chars(&self.context_before, 16).to_string();
            return KeyOutcome::PassThrough;
        }
        match classify_punctuation_in_context(
            ch,
            false,
            false,
            self.last_committed_char,
            &self.context_before,
            self.config.auto_number_punct,
            self.config.slash_to_dunhao,
        ) {
            PunctAction::Direct(s) | PunctAction::CommitWith(s) => {
                let resolved = self.resolve_punct_str(s);
                if resolved.is_empty() {
                    self.last_committed_char = Some(ch);
                    self.context_before.push(ch);
                    self.context_before = last_n_chars(&self.context_before, 16).to_string();
                    return if self.chinese_mode {
                        KeyOutcome::Commit(ch.to_string())
                    } else {
                        KeyOutcome::PassThrough
                    };
                }
                self.last_committed_char = resolved.chars().last();
                self.context_before.push_str(&resolved);
                self.context_before = last_n_chars(&self.context_before, 16).to_string();
                if resolved.len() == 1 && resolved.as_bytes()[0] == ch as u8 {
                    KeyOutcome::PassThrough
                } else {
                    KeyOutcome::Commit(resolved)
                }
            }
            PunctAction::DirectChar => {
                self.last_committed_char = Some(ch);
                self.context_before.push(ch);
                self.context_before = last_n_chars(&self.context_before, 16).to_string();
                if self.chinese_mode {
                    KeyOutcome::Commit(ch.to_string())
                } else {
                    KeyOutcome::PassThrough
                }
            }
            PunctAction::MergeIntoComposition => {
                self.last_committed_char = Some(ch);
                self.context_before.push(ch);
                self.context_before = last_n_chars(&self.context_before, 16).to_string();
                KeyOutcome::PassThrough
            }
        }
    }

    fn resolve_punct_str(&mut self, p: &str) -> String {
        match p {
            "\"" => {
                self.quote_open_double = !self.quote_open_double;
                if self.config.corner_quotes {
                    if self.quote_open_double { "「".into() } else { "」".into() }
                } else if self.quote_open_double {
                    "“".into()
                } else {
                    "”".into()
                }
            }
            "'" => {
                self.quote_open_single = !self.quote_open_single;
                if self.config.corner_quotes {
                    if self.quote_open_single { "『".into() } else { "』".into() }
                } else if self.quote_open_single {
                    "‘".into()
                } else {
                    "’".into()
                }
            }
            other => other.to_string(),
        }
    }

    /// 退格键：优先删除光标前拼音；若未定稿为空但有已定稿段，则回退拆开最后一段（丝滑反悔！）
    pub fn handle_backspace(&mut self) -> KeyOutcome {
        if self.cancel_continuation().is_some() { return KeyOutcome::Consumed; }
        if !self.is_composing() {
            self.pair_commit_id = None;
            return KeyOutcome::PassThrough;
        }
        if self.cursor > 0 {
            self.cursor -= 1;
            self.raw_input.remove(self.cursor);
            if self.raw_input.is_empty() && self.confirmed.is_empty() {
                self.candidates.clear();
                self.highlighted = 0;
            } else {
                self.refresh_candidates();
            }
            return KeyOutcome::Consumed;
        }
        if let Some(seg) = self.confirmed.pop() {
            self.raw_input = format!("{}{}", seg.raw_pinyin, self.raw_input);
            self.cursor = seg.raw_pinyin.len();
            self.refresh_candidates();
            return KeyOutcome::Consumed;
        }
        KeyOutcome::PassThrough
    }

    /// 回车键：原样字母直出（不带撇号），对标微信输入法 A11
    pub fn handle_enter(&mut self) -> KeyOutcome {
        if self.is_continuing() { return self.select_candidate(self.highlighted); }
        self.pair_commit_id = None;
        if !self.is_composing() {
            return KeyOutcome::PassThrough;
        }
        self.commit_raw_input()
    }

    /// Esc 键：整体取消组合
    pub fn handle_escape(&mut self) -> KeyOutcome {
        if self.cancel_continuation().is_some() { return KeyOutcome::Consumed; }
        if self.is_reselecting() { self.last_choice = None; self.clear_composition(); return KeyOutcome::Consumed; }
        self.pair_commit_id = None;
        if !self.is_composing() {
            return KeyOutcome::PassThrough;
        }
        self.clear_composition();
        KeyOutcome::Consumed
    }

    /// 窗口失焦后丢弃逐键解码的工作区，保留选词记录和共享词库。
    pub fn release_idle_memory(&mut self) {
        self.pair_commit_id = None;
        if !self.is_composing() {
            self.decode_cache = DecodeCache::default();
            self.candidates.shrink_to_fit();
        }
    }

    /// 方向键段内编辑：在当前拼音中移动光标
    pub fn handle_left(&mut self) -> KeyOutcome {
        if !self.is_composing() {
            self.pair_commit_id = None;
            return KeyOutcome::PassThrough;
        }
        if self.cursor > 0 {
            self.cursor -= 1;
        }
        KeyOutcome::Consumed
    }

    pub fn handle_right(&mut self) -> KeyOutcome {
        if !self.is_composing() {
            self.pair_commit_id = None;
            return KeyOutcome::PassThrough;
        }
        if self.cursor < self.raw_input.len() {
            self.cursor += 1;
        }
        KeyOutcome::Consumed
    }

    pub fn handle_home(&mut self) -> KeyOutcome {
        if !self.is_composing() {
            self.pair_commit_id = None;
            return KeyOutcome::PassThrough;
        }
        self.cursor = 0;
        KeyOutcome::Consumed
    }

    pub fn handle_end(&mut self) -> KeyOutcome {
        if !self.is_composing() {
            self.pair_commit_id = None;
            return KeyOutcome::PassThrough;
        }
        self.cursor = self.raw_input.len();
        KeyOutcome::Consumed
    }

    /// Shift 单击：组合中 finalize 字母直出并切英文；非组合态切换中英模式
    pub fn handle_shift_tap(&mut self) -> KeyOutcome {
        self.pair_commit_id = None;
        self.chinese_mode = !self.chinese_mode;
        if self.is_composing() {
            return self.commit_raw_input();
        }
        KeyOutcome::Consumed
    }

    pub fn toggle_punctuation_mode(&mut self) {
        self.chinese_punctuation = !self.chinese_punctuation;
    }

    pub fn is_traditional_mode(&self) -> bool {
        self.config.traditional_mode
    }

    pub fn set_traditional_mode(&mut self, traditional: bool) {
        if self.config.traditional_mode == traditional {
            return;
        }
        self.config.traditional_mode = traditional;
        if self.is_composing() {
            self.refresh_candidates();
        }
    }

    pub fn toggle_traditional_mode(&mut self) -> bool {
        let next = !self.config.traditional_mode;
        self.set_traditional_mode(next);
        next
    }

    pub fn is_auto_space(&self) -> bool {
        self.config.auto_space_cjk_latin
    }

    pub fn set_auto_space(&mut self, enabled: bool) {
        self.config.auto_space_cjk_latin = enabled;
    }

    fn maybe_pangu_format(&self, text: &str) -> String {
        if self.config.auto_space_cjk_latin {
            apply_pangu_spacing(text, self.last_committed_char)
        } else {
            text.to_string()
        }
    }

    /// 以词定字：对指定候选（≥2 字非纯英文/Emoji 词）取首字（first=true，对应 `[`）或末字（first=false，对应 `]`）。
    /// 若该候选仅覆盖前缀，则按逐段定稿锁定定字并保留剩余未定稿拼音，不再丢弃后半句！
    pub fn select_candidate_char(&mut self, idx: usize, first: bool) -> Option<KeyOutcome> {
        let chosen = self.candidates.get(idx)?.clone();
        if matches!(
            chosen.source,
            CandidateSource::English | CandidateSource::EmojiOrSymbol | CandidateSource::Special
        ) {
            return None;
        }
        let mut chars = chosen.text.chars();
        let first_ch = chars.next()?;
        let last_ch = chars.next_back()?; // 至少 2 字才会返回 Some
        let picked = if first { first_ch } else { last_ch };
        let clean_len = self.raw_input.bytes().filter(|&b| b != b'\'').count();
        let consumed_raw = map_clean_end_to_raw(&self.raw_input, chosen.end as usize);

        if (chosen.end as usize) < clean_len && consumed_raw < self.raw_input.len() {
            let consumed_py = self.raw_input[..consumed_raw].to_string();
            self.confirmed.push(CommittedSegment {
                raw_pinyin: consumed_py,
                text: picked.to_string(),
                steps: Default::default(),
            });
            self.raw_input = self.raw_input[consumed_raw..]
                .trim_start_matches('\'')
                .to_string();
            self.cursor = self.raw_input.len();
            self.refresh_candidates();
            return Some(KeyOutcome::Consumed);
        }

        let mut full_text = String::new();
        for seg in self.confirmed.drain(..) {
            full_text.push_str(&seg.text);
        }
        full_text.push(picked);
        let out = self.maybe_pangu_format(&full_text);
        self.record_and_reset_commit(&full_text);
        Some(KeyOutcome::Commit(out))
    }

    /// 核心：选中第 `idx` 个候选 —— 支持**逐段定稿（Composition）**！
    /// 如果该候选覆盖全串，整句上屏并学习；如果该候选只覆盖前缀，锁定前缀、把已定稿词加入上下文并继续解码剩余拼音！
    pub fn select_candidate(&mut self, idx: usize) -> KeyOutcome {
        if self.is_reselecting() { return self.stage_reselect(idx); }
        if self.is_continuing() { return self.choose_continuation(idx); }
        let single_commit = self.confirmed.is_empty();
        if idx >= self.candidates.len() {
            return KeyOutcome::Consumed;
        }
        let chosen = self.candidates[idx].clone();
        let clean_len = self.raw_input.bytes().filter(|&b| b != b'\'').count();

        // 计算该候选在 raw_input 中消耗了多少字节（含跳过的撇号）
        let consumed_raw = map_clean_end_to_raw(&self.raw_input, chosen.end as usize);
        let consumed_py = self.raw_input[..consumed_raw].to_string();

        if (chosen.end as usize) >= clean_len || consumed_raw >= self.raw_input.len() {
            // 覆盖完整未定稿串 -> 合并全部已定稿片段，完整上屏并触发 UserDb 学习闭环！
            let mut full_text = String::new();
            let mut all_steps: Vec<PathStep> = Vec::new();
            for seg in self.confirmed.drain(..) {
                full_text.push_str(&seg.text);
                all_steps.extend(seg.steps);
            }
            full_text.push_str(&chosen.text);
            if chosen.flags.contains(WordFlags::PINNED) && chosen.steps.is_empty() {
                // 回补的置顶词没有可靠的音节分段，不能把整句学习到前缀的编码上。
                all_steps.clear();
            } else {
                all_steps.extend(chosen.steps);
            }

            // 繁体模式下 steps 保留原简体，UserDb 与跨词前文始终按简体学习，确保简繁切换不丢失词频与上下文！
            let learn_text: String = if self.config.traditional_mode && !all_steps.is_empty() {
                all_steps.iter().map(|s| s.word.as_str()).collect()
            } else {
                full_text.clone()
            };
            let clean_active: String = self
                .raw_input
                .split('`')
                .next()
                .unwrap_or(&self.raw_input)
                .bytes()
                .filter(|b| b.is_ascii_alphanumeric())
                .map(|b| b.to_ascii_lowercase() as char)
                .collect();
            let chosen_had_typo = chosen.evidence.edits.total_typos() > 0;
            let skipped_tops: Vec<(String, bool)> = if self.config.enable_auto_adapt && idx > 0 {
                self.candidates
                    .iter()
                    .take(idx)
                    .filter(|c| {
                        c.is_full_coverage(clean_active.len())
                            && !c.flags.contains(WordFlags::PINNED)
                            && !c.flags.contains(WordFlags::USER)
                    })
                    .take(2)
                    .map(|c| (c.text.clone(), c.evidence.edits.total_typos() > 0))
                    .collect()
            } else {
                Vec::new()
            };
            // 只把最后一个句末/分句标点之后的连续汉字视为当前强语境，
            // 避免跨句保留 16 字前文导致连续写作/聊天中 skip_penalty 几乎 100% 失效！
            let clause_tail = self
                .context_before
                .rsplit(['。', '！', '？', '；', '，', ',', '.', '!', '?', ';', '\n'])
                .next()
                .unwrap_or("");
            let has_cn_ctx = clause_tail
                .chars()
                .any(|ch| ('\u{4E00}'..='\u{9FFF}').contains(&ch));
            let commit_id = {
                let mut udb = self.write_userdb();
                udb.observe_session_commit(
                    self.pair_commit_id, &self.context_before, &learn_text, &all_steps, idx,
                );
                if self.config.enable_auto_adapt && !clean_active.is_empty() {
                    let skip_refs: Vec<(&str, bool)> = skipped_tops
                        .iter()
                        .map(|(w, t)| (w.as_str(), *t))
                        .collect();
                    udb.observe_selection_feedback(
                        &clean_active,
                        &learn_text,
                        chosen_had_typo,
                        &skip_refs,
                        has_cn_ctx,
                    );
                }
                udb.observe_personal_text(&full_text);
                udb.last_commit_id()
            };
            let out = self.maybe_pangu_format(&full_text);
            let choices = if single_commit && out == full_text {
                self.remember_choices(&out, clean_len)
            } else { None };
            self.record_and_reset_commit(&learn_text);
            self.last_choice = choices;
            self.pair_commit_id = commit_id;
            self.undo_commit_id = commit_id;
            KeyOutcome::Commit(out)
        } else {
            // 确认刚才整词的全拼词头时，保留已识别的简拼词尾作为本次重解码的参考。
            let first = &self.candidates[0];
            let edits = &first.evidence.edits;
            let suffix = (self.config.shuangpin == tj_core::ShuangpinScheme::Full
                && chosen.source == CandidateSource::PrefixPhrase
                && chosen.steps.iter().all(|s| s.kind == tj_core::EdgeKind::Exact)
                && first.is_full_coverage(clean_len)
                && matches!(first.source, CandidateSource::JianpinDict | CandidateSource::Sentence)
                && edits.abbrev.saturating_add(edits.zh_ch_sh_abbrev) >= 2
                && edits.total_typos() == 0)
                .then(|| first.text.strip_prefix(&chosen.text))
                .flatten()
                .filter(|word| word.chars().count() >= 2)
                .map(str::to_owned);
            // 部分前缀选中 -> 逐段定稿，剩余拼音继续以上屏词为前文解码！
            self.confirmed.push(CommittedSegment {
                raw_pinyin: consumed_py,
                text: chosen.text,
                steps: chosen.steps,
            });
            self.raw_input = self.raw_input[consumed_raw..].trim_start_matches('\'').to_string();
            self.cursor = self.raw_input.len();
            self.refresh_candidates();
            if let Some(word) = suffix {
                self.prefer_remaining_term(&word);
            }
            KeyOutcome::Consumed
        }
    }

    // 仅在新列表已召回同一整词时使用。用户明确固定过的位置、屏蔽和个人选择优先。
    fn prefer_remaining_term(&mut self, word: &str) {
        let key = self.raw_input.replace('\'', "");
        let Some(i) = self.candidates.iter().position(|c| {
            c.text == word && c.is_full_coverage(key.len()) && c.steps.len() == 1
                && c.evidence.edits.total_typos() == 0 && c.steps[0].kind.is_abbrev()
        }) else { return };
        let db = self.userdb.read().unwrap_or_else(|e| e.into_inner());
        let personal = |c: &Candidate| tj_filter::nnlm_fusion::is_protected_candidate(c)
            || db.unigram_boost(&key, &c.text) > 0.0;
        if !db.pins_for(&key).is_empty() || self.candidates[..i].iter().any(personal) {
            return;
        }
        self.candidates[..=i].rotate_right(1);
        self.candidates.retain(|c| c.source != CandidateSource::Sentence || c.steps.len() < 2
            || !c.is_full_coverage(key.len()) || c.evidence.edits.is_clean() || personal(c));
    }

    pub fn snapshot(&self) -> SessionSnapshot {
        let confirmed_prefix: String = self.confirmed.iter().map(|s| s.text.as_str()).collect();
        let active_pinyin_display = self.format_active_pinyin();
        let preedit_display = format!("{confirmed_prefix}{active_pinyin_display}");
        SessionSnapshot {
            preedit_display,
            confirmed_prefix,
            active_pinyin_display,
            raw_active_input: self.raw_input.clone(),
            cursor_pos: self.cursor,
            candidates: self.candidates.clone(),
            highlighted: self.highlighted,
            chinese_mode: self.chinese_mode,
            chinese_punctuation: self.chinese_punctuation,
            traditional_mode: self.config.traditional_mode,
        }
    }

    fn format_active_pinyin(&self) -> String {
        if let Some(p) = &self.continuation { return p.base_text().to_owned(); }
        if let Some(base) = self.suffix_base() { return base.to_owned(); }
        if self.is_reselecting() { return self.raw_input.clone(); }
        if self.raw_input.is_empty() {
            return String::new();
        }
        if self.raw_input.starts_with("fy") && self.candidates.first()
            .and_then(|c| c.comment.as_deref()).is_some_and(|cm| cm.starts_with("译 · ")) {
            return self.raw_input.clone();
        }
        // 仓颉方案（1–5 码纯小写）：实时以经典仓颉字根展示预编辑（如 `ab` → `日月`）
        if self.config.shuangpin.is_cangjie()
            && self.raw_input.len() <= 5
            && self.raw_input.bytes().all(|b| b.is_ascii_lowercase())
        {
            return crate::wubi::cangjie_radicals_hint(&self.raw_input);
        }
        // 用户主动输入了撇号的全拼：保留用户手打撇号并对各子段分别执行自动切分，避免插一个 `'` 让整句失去音节分隔
        if self.raw_input.contains('\'')
            && self.config.shuangpin == tj_core::ShuangpinScheme::Full
            && self
                .raw_input
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b == b'\'')
        {
            let parts: Vec<String> = self
                .raw_input
                .split('\'')
                .map(|part| {
                    if part.is_empty() {
                        String::new()
                    } else {
                        segment_raw_pinyin_for_display(part)
                    }
                })
                .collect();
            return parts.join("'");
        }
        // 含非纯字母、大写字母（如 OpenAI / woyongRust）或双拼模式：原样忠实展示，绝不乱插错误撇号
        if self.raw_input.contains('\'')
            || self.config.shuangpin != tj_core::ShuangpinScheme::Full
            || !self.raw_input.bytes().all(|b| b.is_ascii_lowercase())
        {
            return self.raw_input.clone();
        }
        let clean_lower = self.raw_input.to_ascii_lowercase();
        let clean_len = clean_lower.len();

        if let Some(top) = self.candidates.first() {
            // 纯英文/标识符候选：绝不乱插撇号（防 o'rc'al、d'e'e'p's'e'e）
            if top.source == tj_core::CandidateSource::English {
                return self.raw_input.clone();
            }
            if (top.end as usize) == clean_len {
                // 仅当 Top-1 规范音节串去掉撇号后与用户原始按键「逐字节完全一致」时，
                // 才采用它的逐音节撇号切分（如 jintiantianqibucuo -> jin'tian'tian'qi'bu'cuo）。
                // 绝不把简拼/残尾/容错（如 w -> wo、wm -> wo'men、jint -> jin'tian）回填进预编辑串！
                let sig = top.reading_signature();
                if !sig.is_empty()
                    && top.evidence.edits.is_clean()
                    && sig.bytes().filter(|&b| b != b'\'').eq(clean_lower.bytes())
                {
                    return sig;
                }

                // 多步候选：按 step 的原始字节起止边界切分，并对多音节 step 内部继续按合法音节细切，
                // 严格保证去掉撇号后逐字节等于用户原始按键！
                if top.steps.len() > 1 {
                    let mut out = String::with_capacity(clean_len + top.steps.len() * 2);
                    let mut pos = 0usize;
                    let mut valid = true;
                    for (i, step) in top.steps.iter().enumerate() {
                        let s = step.start as usize;
                        let e = step.end as usize;
                        if s != pos || e <= s || e > self.raw_input.len() {
                            valid = false;
                            break;
                        }
                        if i > 0 {
                            out.push('\'');
                        }
                        if step.kind == tj_core::EdgeKind::English
                            || step.kind == tj_core::EdgeKind::Literal
                        {
                            // 英文/字面步原样透传用户按键（如 shurflogo -> shu'r'f'logo，严禁把 logo 切成 lo'g'o）
                            out.push_str(&self.raw_input[s..e]);
                        } else {
                            out.push_str(&segment_raw_pinyin_for_display(&self.raw_input[s..e]));
                        }
                        pos = e;
                    }
                    if valid && pos == self.raw_input.len() {
                        return out;
                    }
                }
            }
        }
        // 单整词混拼/残尾/长简拼（如 xig -> xi'g、nih -> ni'h、mulandangh -> mu'lan'dang'h、jjfjj -> j'j'f'j'j）：
        // 按最大合法音节 DP 切分用户实际输入，绝不增删或改写任何一个字母！
        segment_raw_pinyin_for_display(&self.raw_input)
    }

    fn refresh_candidates(&mut self) {
        self.local_frame = None;
        self.pager = None;
        self.wubi_exact_count = 0;
        if self.raw_input.is_empty() {
            self.candidates.clear();
            self.highlighted = 0;
            return;
        }
        // 组合当前有效前文 = 跨 Commit 前文 + 本次作文已定稿前缀（繁体模式下用 steps 原简体以匹配 LM）
        let effective_ctx = self.effective_context();
        if self.config.shuangpin.uses_table_bundle() {
            if let Some(table) = self
                .wubi
                .as_ref()
                .and_then(|b| b.table_for(self.config.shuangpin))
                .cloned()
            {
                let mut cache = std::mem::take(&mut self.decode_cache);
                let (cands, exact_cnt) = self.query_table_scheme_inner(
                    &table,
                    &self.raw_input.clone(),
                    &effective_ctx,
                    Some(&mut cache),
                );
                self.decode_cache = cache;
                self.candidates = cands;
                self.wubi_exact_count = exact_cnt;
                self.highlighted = 0;
                return;
            }
        }
        self.candidates = self.query_once_cached(&self.raw_input.clone(), &effective_ctx);
        self.highlighted = 0;
        self.rank_page(false);
    }

    /// 通用形码（五笔 86/98/新世纪、仓颉三/五/六代）与小鹤音形查码 + 上下文重码排序 + 拼音/双拼无缝混输
    fn query_table_scheme_inner(
        &self,
        table: &WubiTable,
        raw_input: &str,
        context_before: &str,
        cache: Option<&mut DecodeCache>,
    ) -> (Vec<Candidate>, usize) {
        let scheme = self.config.shuangpin;
        let max_len = table.max_code_len();
        let is_cangjie = scheme.is_cangjie();
        let is_yinxing = scheme.is_yinxing();
        let limit = self.config.max_candidates.clamp(16, 48);
        let is_pure_lower = !raw_input.is_empty()
            && raw_input.bytes().all(|b| b.is_ascii_lowercase());

        let mut out: Vec<Candidate> = Vec::new();
        let mut exact_count = 0usize;

        if is_pure_lower && raw_input.len() <= max_len {
            let udb = self.read_userdb();
            let res = table.query_with_context(
                raw_input,
                &udb,
                Some(&self.lm),
                context_before,
                self.config.traditional_mode,
                limit,
                is_cangjie,
            );
            exact_count = res.exact_count;
            out = res.candidates;
        }

        // 小鹤音形双引擎融合：超过 4 码直接走小鹤双拼整句连打；2–4 码且精确音形未占满时，顺滑补入小鹤双拼候选
        if is_yinxing {
            let need_sp_sentence = raw_input.len() > max_len
                || raw_input.contains('\'')
                || !is_pure_lower
                || (raw_input.len() >= 2 && out.len() < limit);
            if need_sp_sentence {
                let udb = self.read_userdb();
                let sp_cands = self.pinyin_candidates(raw_input, context_before, &udb, cache);
                let max_sp = if raw_input.len() > max_len || exact_count == 0 {
                    limit
                } else {
                    8
                };
                for c in sp_cands.into_iter().take(max_sp) {
                    if out.len() >= limit {
                        break;
                    }
                    if out.iter().any(|w| w.text == c.text) {
                        continue;
                    }
                    out.push(c);
                }
            }
            return (out, exact_count);
        }

        // 形码（五笔 / 仓颉）拼音混输：开启混输且无精确命中/候选较少/超满码时调用拼音主引擎兜底并反查编码提示
        let need_pinyin_mix = self.config.wubi_pinyin_mix
            && !raw_input.contains('z')
            && (raw_input.len() > max_len
                || raw_input.contains('\'')
                || !is_pure_lower
                || (raw_input.len() >= 2 && (exact_count == 0 || out.len() < 4)));

        if need_pinyin_mix {
            let udb = self.read_userdb();
            let py_cands = self.pinyin_candidates(raw_input, context_before, &udb, cache);
            let max_py = if exact_count == 0 { limit } else { 6 };
            for mut c in py_cands.into_iter().take(max_py) {
                if out.len() >= limit {
                    break;
                }
                if out.iter().any(|w| w.text == c.text) {
                    continue;
                }
                let lookup_key = if self.config.traditional_mode && !c.steps.is_empty() {
                    c.steps.iter().map(|s| s.word.as_str()).collect::<String>()
                } else {
                    c.text.clone()
                };
                if let Some(code) = table.reverse_code(&lookup_key) {
                    if is_cangjie {
                        c.comment = Some(format!(
                            "仓颉 · {} {}",
                            crate::wubi::cangjie_radicals_hint(code),
                            code
                        ));
                    } else {
                        c.comment = Some(format!("五笔 · {code}"));
                    }
                } else if c.comment.is_none() && c.source != CandidateSource::English {
                    c.comment = Some("拼音".to_string());
                }
                out.push(c);
            }
        }

        (out, exact_count)
    }

    /// 标点顺手上屏并补齐 UserDb 学习与撤回闭环（仅对已转换的词句学习，不含末尾标点）
    fn finalize_all_with_learning(&mut self) -> (String, Option<u64>) {
        let mut out = String::new();
        let mut all_steps: Vec<PathStep> = Vec::new();
        for seg in self.confirmed.drain(..) {
            out.push_str(&seg.text);
            all_steps.extend(seg.steps);
        }
        let idx = self.highlighted;
        let mut can_learn = false;
        if let Some(top) = self.candidates.get(idx).cloned() {
            out.push_str(&top.text);
            let consumed = map_clean_end_to_raw(&self.raw_input, top.end as usize);
            let tail: String = self.raw_input[consumed..]
                .chars()
                .filter(|&ch| ch != '\'')
                .collect();
            if tail.is_empty()
                && !matches!(
                    top.source,
                    CandidateSource::EmojiOrSymbol | CandidateSource::Special
                )
            {
                if top.flags.contains(WordFlags::PINNED) && top.steps.is_empty() {
                    all_steps.clear();
                } else {
                    all_steps.extend(top.steps);
                }
                can_learn = !all_steps.is_empty();
            } else {
                out.push_str(&tail);
            }
        } else {
            out.push_str(&self.raw_input.replace('\'', ""));
        }

        let commit_id = if can_learn {
            let learn_text: String = if self.config.traditional_mode && !all_steps.is_empty() {
                all_steps.iter().map(|s| s.word.as_str()).collect()
            } else {
                out.clone()
            };
            let mut udb = self.write_userdb();
            udb.observe_session_commit(
                self.pair_commit_id, &self.context_before, &learn_text, &all_steps, idx,
            );
            udb.observe_personal_text(&out);
            udb.last_commit_id()
        } else {
            None
        };
        (out, commit_id)
    }

    fn commit_raw_input(&mut self) -> KeyOutcome {
        let mut out: String = self.confirmed.iter().map(|s| s.text.as_str()).collect();
        out.push_str(&self.raw_input.replace('\'', ""));
        let formatted = self.maybe_pangu_format(&out);
        self.record_and_reset_commit(&out);
        KeyOutcome::Commit(formatted)
    }

    fn record_and_reset_commit(&mut self, committed: &str) {
        self.last_choice = None;
        self.undo_commit_id = None;
        self.pair_commit_id = None;
        self.context_before.push_str(committed);
        // 上下文窗口保留最近 16 个字符即可
        let trimmed = last_n_chars(&self.context_before, 16).to_string();
        self.context_before = trimmed;
        self.last_committed_char = committed.chars().last();
        self.clear_composition();
    }

    /// 误选回撤降权：扣回刚刚在 15 秒内上屏的误选词权重，并同步从前文上下文尾端摘除
    pub fn revert_last_commit(&mut self) -> Option<String> {
        self.pair_commit_id = None;
        if !self.config.enable_backspace_revert {
            return None;
        }
        let id = self.undo_commit_id.take()?;
        let reverted = {
            let mut db = self.write_userdb();
            if db.last_commit_id() != Some(id) {
                return None;
            }
            db.revert_last_commit()?
        };
        if let Some(stripped) = self.context_before.strip_suffix(&reverted) {
            self.context_before = stripped.to_string();
            self.last_committed_char = self.context_before.chars().last();
        }
        Some(reverted)
    }

    /// 拼音/双拼末尾反引号辅助码筛字（如 `li` + `` ` `` + `mz` -> 李、`ming` + `` ` `` + `ry` -> 明）。
    /// 对单音节自动补齐词典全量同音单字（含中低频/生僻字），支持多字词末字/首字辅助筛选，
    /// 并将候选 `end` 映射至完整输入长度，确保选字上屏清空尾码且不污染 UserDb 学习。
    fn eval_aux_filtered_candidates(
        &self,
        py_part: &str,
        aux_part: &str,
        raw_input: &str,
        context_before: &str,
    ) -> Vec<Candidate> {
        let full_clean_len = raw_input.bytes().filter(|&b| b != b'\'').count() as u16;
        let udb = self.read_userdb();
        let mut base = self.pinyin_candidates(py_part, context_before, &udb, None);

        // 若 py_part 经双拼展开后恰好是单个合法音节，补全该音节下全量同音单字（最高 400 字），
        // 避免生僻字因首屏截断而无法被辅助码筛出。
        let expanded_py = if self.config.shuangpin.is_shuangpin()
            || self.config.shuangpin.is_yinxing()
        {
            tj_core::shuangpin::expand_shuangpin(self.config.shuangpin, py_part)
                .map(|sp| sp.full_pinyin)
        } else {
            None
        };
        let single_syl = expanded_py
            .as_deref()
            .unwrap_or(py_part)
            .trim_matches('\'');
        let syl_tbl = tj_core::SyllableTable::global();
        if let Some(syl_id) = syl_tbl.lookup(single_syl) {
            let mut seen_chars: std::collections::HashSet<String> = base
                .iter()
                .filter(|c| c.text.chars().count() == 1)
                .map(|c| c.text.clone())
                .collect();
            let cnt = self.dict.char_count(syl_id).min(400);
            for i in 0..cnt {
                let Some(entry) = self.dict.lookup_char_at(syl_id, i) else {
                    break;
                };
                if udb.is_blocked(py_part, entry.word) || udb.is_blocked("*", entry.word) {
                    continue;
                }
                let text = if self.config.traditional_mode {
                    tj_filter::s2t::to_traditional(entry.word)
                } else {
                    entry.word.to_owned()
                };
                if !seen_chars.insert(text.clone()) {
                    continue;
                }
                let mut steps = SmallVec::new();
                steps.push(PathStep {
                    start: 0,
                    end: py_part.len() as u16,
                    pinyin: single_syl.to_owned(),
                    word: entry.word.to_owned(),
                    kind: tj_core::EdgeKind::Exact,
                    freq: entry.freq,
                });
                let mut ev = PathEvidence::default();
                ev.lex_score = f64::from(entry.freq).ln_1p();
                base.push(Candidate {
                    text,
                    start: 0,
                    end: full_clean_len,
                    steps,
                    source: CandidateSource::Sentence,
                    flags: WordFlags::COMMON,
                    evidence: ev,
                    comment: None,
                });
            }
        }

        // 所有经辅助码视图展示的候选均覆盖完整输入串（含反引号及尾码），
        // 但保留 steps 中的原始拼音用于 UserDb 干净学习。
        for c in &mut base {
            c.end = full_clean_len;
        }

        // 仅敲下反引号尚未输入辅助码字母：展示原候选并附单字/多字末字部件提示，方便即看即筛
        if aux_part.is_empty() {
            for c in base.iter_mut().take(18) {
                if c.comment.is_none() {
                    let hint_ch = if c.text.chars().count() == 1 {
                        c.text.chars().next()
                    } else if c.text.chars().all(tj_core::is_common_han) {
                        c.text.chars().last()
                    } else {
                        None
                    };
                    if let Some(ch) = hint_ch {
                        if let Some(hint) = tj_filter::umode::aux_hint(ch) {
                            c.comment = Some(hint);
                        }
                    }
                }
            }
            return base;
        }

        // 按辅助码分级筛选：
        // - 单字优先（is_single = true）：精确首尾双码(3) > 首部件(2) > 含部件(1)
        // - 多字词兜底：末字部件优先 > 首字部件 > 中间任意字部件（支持三字词与人名中间字消歧）
        let mut matched: Vec<(bool, u8, u32, usize, Candidate)> = Vec::new();
        for (orig_idx, mut c) in base.iter().cloned().enumerate() {
            if matches!(
                c.source,
                CandidateSource::English | CandidateSource::EmojiOrSymbol | CandidateSource::Special
            ) {
                continue;
            }
            let simp_text: String = if self.config.traditional_mode && !c.steps.is_empty() {
                c.steps.iter().map(|s| s.word.as_str()).collect()
            } else {
                c.text.clone()
            };
            let char_cnt = simp_text.chars().count();
            if char_cnt == 1 {
                if let Some(ch) = simp_text.chars().next() {
                    if let Some((tier, hint)) = tj_filter::umode::match_aux_code(ch, aux_part) {
                        let freq = c.steps.first().map_or(0, |s| s.freq);
                        c.comment = Some(hint);
                        matched.push((true, tier, freq, orig_idx, c));
                    }
                }
            } else if char_cnt >= 2 {
                let last_match = simp_text
                    .chars()
                    .last()
                    .and_then(|ch| tj_filter::umode::match_aux_code(ch, aux_part));
                let first_match = simp_text
                    .chars()
                    .next()
                    .and_then(|ch| tj_filter::umode::match_aux_code(ch, aux_part));
                let mut best = match (last_match, first_match) {
                    (Some((tl, hl)), Some((tf, hf))) => {
                        if tl >= tf { Some((tl, hl)) } else { Some((tf, hf)) }
                    }
                    (Some(x), None) | (None, Some(x)) => Some(x),
                    (None, None) => None,
                };
                if best.is_none() && char_cnt >= 3 {
                    for ch in simp_text.chars().skip(1).take(char_cnt - 2) {
                        if let Some((tm, hm)) = tj_filter::umode::match_aux_code(ch, aux_part) {
                            best = Some((tm.saturating_sub(1), hm));
                            break;
                        }
                    }
                }
                if let Some((tier, hint)) = best {
                    let freq = c.steps.first().map_or(0, |s| s.freq);
                    c.comment = Some(hint);
                    matched.push((false, tier, freq, orig_idx, c));
                }
            }
        }

        if matched.is_empty() {
            return base;
        }
        matched.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| b.1.cmp(&a.1))
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| a.3.cmp(&b.3))
        });
        matched.into_iter().take(36).map(|(_, _, _, _, c)| c).collect()
    }

    /// 纯离线 `fy` 中↔英快捷翻译（支持 `fy'词` 显式引导或 `fy` + ≥3 字母无撇号连打）
    fn eval_offline_translate(&self, raw_input: &str, context_before: &str) -> Option<Vec<Candidate>> {
        if !raw_input.is_ascii() || !raw_input.starts_with("fy") {
            return None;
        }
        let (explicit, rest) = if let Some(r) = raw_input.strip_prefix("fy'") {
            (true, r)
        } else {
            (false, &raw_input[2..])
        };
        let min_len = if explicit { 2 } else { 3 };
        let clean_rest: String = rest
            .bytes()
            .filter(|&b| b != b'\'')
            .map(|b| b as char)
            .collect();
        if clean_rest.len() < min_len || !clean_rest.bytes().all(|b| b.is_ascii_alphabetic()) {
            return None;
        }

        let clean_total = raw_input.bytes().filter(|&b| b != b'\'').count() as u16;
        let mut out: Vec<Candidate> = Vec::new();

        let make_cand = |text: String, comment: Option<String>, score: f64, is_en: bool| {
            let mut ev = tj_core::PathEvidence::default();
            ev.lex_score = score;
            Candidate {
                text,
                start: 0,
                end: clean_total,
                steps: smallvec::SmallVec::new(),
                source: if is_en {
                    tj_core::CandidateSource::English
                } else {
                    tj_core::CandidateSource::Special
                },
                flags: if is_en {
                    tj_core::WordFlags::ENGLISH
                } else {
                    tj_core::WordFlags::COMMON
                },
                evidence: ev,
                comment,
            }
        };

        let joined = clean_rest.to_ascii_lowercase();
        if let Some((phrase, zh)) = tj_filter::engloss::english_phrase(&joined) {
            let text = if self.config.traditional_mode {
                tj_filter::s2t::to_traditional(zh)
            } else {
                zh.to_owned()
            };
            return Some(vec![
                make_cand(text, Some(format!("译 · {phrase}")), 100.0, false),
                make_cand(phrase.to_owned(), None, 50.0, true),
            ]);
        }

        // 未输完的短语不能把 fy 连同首字母当成英文缩写扩写。已有单词翻译仍然可选。
        if tj_filter::engloss::english_phrase_prefix(&joined)
            && tj_filter::engloss::translate_en_to_zh(&joined, 1).is_empty()
        {
            return Some(vec![make_cand(raw_input.to_string(), None, 50.0, true)]);
        }

        // 1. 优先尝试英→中翻译（如 fyapple / fy'latency / fycomputer）：
        // 若输入不在主英文词典中且是清晰 2+ 音节中文拼音（如 fyshouji），跳过 ECDICT 中的拼音脏词条，优先走汉→英翻译！
        let in_en_dict = self.dict.lookup_english_exact(&clean_rest).is_some()
            || clean_rest
                .strip_suffix('s')
                .is_some_and(|st| st.len() >= 3 && self.dict.lookup_english_exact(st).is_some())
            || clean_rest
                .strip_suffix("ed")
                .is_some_and(|st| st.len() >= 3 && self.dict.lookup_english_exact(st).is_some())
            || clean_rest
                .strip_suffix("ing")
                .is_some_and(|st| st.len() >= 3 && self.dict.lookup_english_exact(st).is_some());
        let is_multi_syllable_pinyin = tj_core::SyllableTable::global()
            .segment_min_syllables(&clean_rest)
            .is_some_and(|segs| segs.len() >= 2);
        let en_to_zh_fallback = tj_filter::engloss::translate_en_to_zh(&clean_rest, 5);
        if !en_to_zh_fallback.is_empty() && (in_en_dict || !is_multi_syllable_pinyin) {
            for (i, zh) in en_to_zh_fallback.into_iter().enumerate() {
                let text = if self.config.traditional_mode {
                    tj_filter::s2t::to_traditional(&zh)
                } else {
                    zh
                };
                if !out.iter().any(|c| c.text == text) {
                    out.push(make_cand(
                        text,
                        Some(format!("译 · {clean_rest}")),
                        100.0 - i as f64,
                        false,
                    ));
                }
            }
            out.push(make_cand(clean_rest.clone(), None, 50.0, true));
            return Some(out);
        }

        // 2. 再尝试汉→英翻译：将 rest 解码为中文词，再反查本地 11.7MB 双语词典并按主词典高频英文排序
        let udb = self.read_userdb();
        let sp_expanded = if self.config.shuangpin.is_shuangpin()
            || self.config.shuangpin.is_yinxing()
        {
            tj_core::shuangpin::expand_shuangpin(self.config.shuangpin, rest)
        } else {
            None
        };
        let decode_rest = sp_expanded
            .as_ref()
            .map(|sp| sp.full_pinyin.as_str())
            .unwrap_or(rest);
        let mut decoded = SentenceDecoder::decode(
            decode_rest,
            context_before,
            &self.dict,
            &self.lm,
            &udb,
            &self.config,
        );
        CandidateRanker::rank(
            &mut decoded.candidates,
            &decoded.clean_input,
            decoded.has_exact_full_cover,
            &udb,
            &self.config,
        );

        let mut zh_queries: Vec<String> = Vec::new();
        for c in decoded.candidates.iter().take(6) {
            if !c.is_full_coverage(decoded.clean_input.len()) {
                continue;
            }
            let c_len = c.text.chars().count();
            let pure_cjk = c.text.chars().all(|ch| ('\u{4E00}'..='\u{9FFF}').contains(&ch));
            if pure_cjk && ((explicit && (1..=6).contains(&c_len)) || (2..=6).contains(&c_len)) {
                if !zh_queries.contains(&c.text) {
                    zh_queries.push(c.text.clone());
                    if zh_queries.len() >= 2 {
                        break;
                    }
                }
            }
        }

        let mut score = 100.0;
        for zh in &zh_queries {
            let hits = tj_filter::engloss::translate_zh_to_en(zh, 5, |w| {
                self.dict
                    .lookup_english_exact(w)
                    .map(|h| h.freq)
                    .unwrap_or(0)
            });
            for (en, _gloss) in hits {
                if !out.iter().any(|c| c.text.eq_ignore_ascii_case(&en)) {
                    out.push(make_cand(en, Some(format!("译 · {zh}")), score, true));
                    score -= 1.0;
                    if out.len() >= 6 {
                        break;
                    }
                }
            }
            if out.len() >= 6 {
                break;
            }
        }

        if out.is_empty() {
            if !en_to_zh_fallback.is_empty() {
                for (i, zh) in en_to_zh_fallback.into_iter().enumerate() {
                    let text = if self.config.traditional_mode {
                        tj_filter::s2t::to_traditional(&zh)
                    } else {
                        zh
                    };
                    if !out.iter().any(|c| c.text == text) {
                        out.push(make_cand(
                            text,
                            Some(format!("译 · {clean_rest}")),
                            100.0 - i as f64,
                            false,
                        ));
                    }
                }
                out.push(make_cand(clean_rest, None, 50.0, true));
                return Some(out);
            }
            return None;
        }
        if let Some(first_zh) = zh_queries.first() {
            let text = if self.config.traditional_mode {
                tj_filter::s2t::to_traditional(first_zh)
            } else {
                first_zh.clone()
            };
            out.push(make_cand(text, Some("原词".to_string()), 40.0, false));
        }
        Some(out)
    }

    fn clear_composition(&mut self) {
        self.continuation = None;
        self.set_local_ranker(None, 0);
        self.decode_cache.clear_prefix();
        self.confirmed.clear();
        self.raw_input.clear();
        self.cursor = 0;
        self.candidates.clear();
        self.wubi_exact_count = 0;
        self.pager = None;
        self.highlighted = 0;
    }
}

fn map_clean_end_to_raw(raw: &str, clean_end: usize) -> usize {
    let mut clean_seen = 0usize;
    for (idx, b) in raw.bytes().enumerate() {
        if b == b'\'' {
            continue;
        }
        if clean_seen == clean_end {
            return idx;
        }
        clean_seen += 1;
    }
    raw.len()
}

/// 对用户原始纯字母拼音做最小代价合法音节 DP 切分（仅插入 `'`，绝不增删或改写任何字母）。
/// 例：xig -> xi'g、laosh -> lao'sh、mulandangh -> mu'lan'dang'h、jjfjj -> j'j'f'j'j。
fn segment_raw_pinyin_for_display(raw: &str) -> String {
    let n = raw.len();
    if n <= 1 || !raw.is_ascii() {
        return raw.to_string();
    }
    let low = raw.to_ascii_lowercase();
    let syl_tbl = tj_core::SyllableTable::global();
    if syl_tbl.is_normal_syllable(&low) {
        return raw.to_string();
    }

    const INF: u32 = u32::MAX / 4;
    let mut dp = vec![INF; n + 1];
    let mut prev = vec![0usize; n + 1];
    dp[0] = 0;

    for i in 0..n {
        if dp[i] >= INF {
            continue;
        }
        // 1) 完整合法音节（长度 1..=6，长音节代价更低，鼓励贪心成完整音节）
        let max_end = (i + 6).min(n);
        for j in (i + 1)..=max_end {
            if syl_tbl.is_normal_syllable(&low[i..j]) {
                let len = (j - i) as u32;
                let cost = if len == 1 { 12 } else { 10 - len };
                if dp[i] + cost < dp[j] {
                    dp[j] = dp[i] + cost;
                    prev[j] = i;
                }
            }
        }
        // 2) 翘舌双字母声母 zh/ch/sh
        if i + 2 <= n && matches!(&low[i..i + 2], "zh" | "ch" | "sh") {
            let cost = 14;
            if dp[i] + cost < dp[i + 2] {
                dp[i + 2] = dp[i] + cost;
                prev[i + 2] = i;
            }
        }
        // 3) 单字母简拼/残尾声母兜底
        let cost = 18;
        if dp[i] + cost < dp[i + 1] {
            dp[i + 1] = dp[i] + cost;
            prev[i + 1] = i;
        }
    }

    if dp[n] >= INF {
        return raw.to_string();
    }
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut cur = n;
    while cur > 0 {
        let p = prev[cur];
        spans.push((p, cur));
        cur = p;
    }
    spans.reverse();
    let mut out = String::with_capacity(n + spans.len());
    for (idx, (s, e)) in spans.into_iter().enumerate() {
        if idx > 0 {
            out.push('\'');
        }
        out.push_str(&raw[s..e]);
    }
    out
}

fn last_n_chars(s: &str, n: usize) -> &str {
    let total = s.chars().count();
    if total <= n {
        return s;
    }
    match s.char_indices().nth(total - n) {
        Some((idx, _)) => &s[idx..],
        None => "",
    }
}

fn make_personal_candidate(value: &str, kind_label: &str, end_len: u16) -> Candidate {
    Candidate {
        text: value.to_string(),
        start: 0,
        end: end_len,
        steps: SmallVec::new(),
        source: CandidateSource::UserDict,
        flags: WordFlags::USER,
        evidence: PathEvidence::default(),
        comment: Some(kind_label.to_string()),
    }
}

#[inline]
fn is_cjk_han(c: char) -> bool {
    matches!(
        c as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF | 0x20000..=0x2A6DF
    )
}

#[inline]
fn needs_pangu_gap(left: char, right: char) -> bool {
    (is_cjk_han(left) && right.is_ascii_alphanumeric())
        || (left.is_ascii_alphanumeric() && is_cjk_han(right))
}

/// 盘古之白：在汉字与 ASCII 字母/数字边界自动补单个空格（保留 URL/小数/标点原样，支持跨次上屏衔接）
pub fn apply_pangu_spacing(text: &str, prev_char: Option<char>) -> String {
    if text.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(text.len() + 4);
    let mut prev = prev_char;
    for ch in text.chars() {
        if let Some(p) = prev {
            if needs_pangu_gap(p, ch) {
                out.push(' ');
            }
        }
        out.push(ch);
        prev = Some(ch);
    }
    out
}
