//! End-side neural language model (next-word / slow-path reranking) backed by ONNX Runtime.
//!
//! Model package directory layout (produced by `experiments/nnlm/export_onnx.py`):
//!   nnlm.json             metadata (`format: tj-nnlm-v1`)
//!   nnlm_step.ort         mmap-friendly ORT graph (preferred)
//!   nnlm_*.onnx           source/fallback graph
//!   nnlm_tokenizer.bin    compact tokenizer tables (`TJNNLM1\0`)

use crate::gram::LmError;
use ort::session::Session;
use ort::value::Tensor;
use rustc_hash::FxHashMap;
use serde::Deserialize;
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const NNLM_META_FILE: &str = "nnlm.json";
pub const NNLM_TOKENIZER_MAGIC: &[u8; 8] = b"TJNNLM1\0";
const TOKENIZER_CHAR_BERT: u8 = 0;
const TOKENIZER_BYTE_BPE: u8 = 1;
const TOKENIZER_WORDPIECE: u8 = 2;
const WORDPIECE_MAX_INPUT_CHARS: usize = 100;
const SCORE_BATCH_MAX: usize = 4;
const SCORE_BATCH_MAX_K: usize = 12;

#[derive(Debug, Clone, Deserialize, Default)]
pub struct NnlmMeta {
    #[serde(default)]
    pub format: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub base_model: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub attribution: String,
    #[serde(default)]
    pub quantization: String,
    #[serde(default)]
    pub graph: String,
    #[serde(default)]
    pub onnx_fallback: String,
    #[serde(default)]
    pub vocab_size: usize,
    #[serde(default)]
    pub tokenizer_entries: usize,
    #[serde(default)]
    pub tokenizer_max_id: i64,
    #[serde(default)]
    pub tokenizer_kind: String,
    #[serde(default)]
    pub tokenizer_file: String,
    #[serde(default)]
    pub bos_id: Option<i64>,
    #[serde(default)]
    pub eos_id: Option<i64>,
    #[serde(default)]
    pub pad_id: Option<i64>,
    #[serde(default)]
    pub unk_id: Option<i64>,
    #[serde(default)]
    pub max_context_tokens: usize,
    #[serde(default)]
    pub max_candidate_tokens: usize,
    #[serde(default)]
    pub add_bos: bool,
    #[serde(default)]
    pub normalization: String,
    #[serde(default)]
    pub do_lower_case: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NnlmTokenizerKind {
    CharBert,
    ByteBpe,
    WordPiece,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NnlmScore {
    pub log_prob: f32,
    pub norm_score: f32,
    pub token_count: u32,
}

impl NnlmScore {
    pub const EMPTY: Self = Self {
        log_prob: f32::NEG_INFINITY,
        norm_score: f32::NEG_INFINITY,
        token_count: 0,
    };

    pub fn is_valid(&self) -> bool {
        self.token_count > 0 && self.norm_score.is_finite()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NnlmTokenLogit {
    pub token_id: u32,
    pub log_prob: f32,
}

struct ByteReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> ByteReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], LmError> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|&e| e <= self.data.len())
            .ok_or_else(|| LmError::InvalidFormat("truncated nnlm_tokenizer.bin".into()))?;
        let out = &self.data[self.pos..end];
        self.pos = end;
        Ok(out)
    }

    fn u8(&mut self) -> Result<u8, LmError> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, LmError> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn i64(&mut self) -> Result<i64, LmError> {
        let b = self.take(8)?;
        Ok(i64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }
}

fn special_id(v: i64) -> Option<u32> {
    if v >= 0 && v <= u32::MAX as i64 {
        Some(v as u32)
    } else {
        None
    }
}

pub struct NnlmTokenizer {
    kind: NnlmTokenizerKind,
    token_count: usize,
    max_id: u32,
    bos_id: Option<u32>,
    eos_id: Option<u32>,
    pad_id: Option<u32>,
    unk_id: Option<u32>,
    byte_to_id: [u32; 256],
    merges: FxHashMap<u64, (u32, u32)>,
    char_to_id: FxHashMap<char, u32>,
    word_vocab: FxHashMap<String, u32>,
}

impl NnlmTokenizer {
    pub fn from_file(path: &Path) -> Result<Self, LmError> {
        let bytes = std::fs::read(path)?;
        Self::from_bytes(&bytes)
    }

    pub fn from_bytes(data: &[u8]) -> Result<Self, LmError> {
        let mut rd = ByteReader::new(data);
        let magic = rd.take(8)?;
        if magic != NNLM_TOKENIZER_MAGIC {
            return Err(LmError::InvalidFormat(
                "nnlm_tokenizer.bin magic mismatch".into(),
            ));
        }
        let kind_byte = rd.u8()?;
        rd.take(3)?;
        let kind = match kind_byte {
            TOKENIZER_CHAR_BERT => NnlmTokenizerKind::CharBert,
            TOKENIZER_BYTE_BPE => NnlmTokenizerKind::ByteBpe,
            TOKENIZER_WORDPIECE => NnlmTokenizerKind::WordPiece,
            other => {
                return Err(LmError::InvalidFormat(format!(
                    "unknown nnlm tokenizer kind: {other}"
                )))
            }
        };
        let token_count = rd.u32()? as usize;
        let bos_id = special_id(rd.i64()?);
        let eos_id = special_id(rd.i64()?);
        let pad_id = special_id(rd.i64()?);
        let unk_id = special_id(rd.i64()?);
        let mut raw_byte_table = [0i64; 256];
        for slot in &mut raw_byte_table {
            *slot = rd.i64()?;
        }
        let merge_count = rd.u32()? as usize;
        let mut raw_merges = Vec::with_capacity(merge_count);
        for _ in 0..merge_count {
            let a = rd.u32()?;
            let b = rd.u32()?;
            let new_id = rd.u32()?;
            raw_merges.push((a, b, new_id));
        }
        let mut max_id = 0u32;
        let mut char_to_id = FxHashMap::default();
        let mut word_vocab = FxHashMap::default();
        if kind == NnlmTokenizerKind::WordPiece {
            word_vocab.reserve(token_count);
        }
        for _ in 0..token_count {
            let id = rd.u32()?;
            let len = rd.u32()? as usize;
            let raw = rd.take(len)?;
            max_id = max_id.max(id);
            match kind {
                NnlmTokenizerKind::CharBert => {
                    if let Ok(s) = std::str::from_utf8(raw) {
                        let mut chars = s.chars();
                        if let (Some(ch), None) = (chars.next(), chars.next()) {
                            char_to_id.insert(ch, id);
                        }
                    }
                }
                NnlmTokenizerKind::WordPiece => {
                    if let Ok(s) = std::str::from_utf8(raw) {
                        word_vocab.insert(s.to_string(), id);
                    }
                }
                NnlmTokenizerKind::ByteBpe => {}
            }
        }

        let unk_fallback = unk_id.unwrap_or(0);
        let mut byte_to_id = [unk_fallback; 256];
        if kind == NnlmTokenizerKind::ByteBpe {
            for (b, &raw) in raw_byte_table.iter().enumerate() {
                byte_to_id[b] = special_id(raw).unwrap_or(unk_fallback);
            }
        }
        let mut merges = FxHashMap::default();
        merges.reserve(raw_merges.len());
        if kind == NnlmTokenizerKind::ByteBpe {
            for (rank, (a, b, new_id)) in raw_merges.into_iter().enumerate() {
                let key = ((a as u64) << 32) | b as u64;
                merges.insert(key, (rank as u32, new_id));
            }
        }

        Ok(Self {
            kind,
            token_count,
            max_id,
            bos_id,
            eos_id,
            pad_id,
            unk_id,
            byte_to_id,
            merges,
            char_to_id,
            word_vocab,
        })
    }

    #[inline]
    pub fn kind(&self) -> NnlmTokenizerKind {
        self.kind
    }

    #[inline]
    pub fn token_count(&self) -> usize {
        self.token_count
    }

    #[inline]
    pub fn max_id(&self) -> u32 {
        self.max_id
    }

    #[inline]
    pub fn unk_id(&self) -> u32 {
        self.unk_id.unwrap_or(0)
    }

    pub fn fallback_prefix_id(&self) -> u32 {
        self.bos_id
            .or(self.eos_id)
            .or(self.pad_id)
            .unwrap_or(0)
    }

    pub fn encode(&self, text: &str) -> Vec<u32> {
        if text.is_empty() {
            return Vec::new();
        }
        match self.kind {
            NnlmTokenizerKind::ByteBpe => self.encode_byte_bpe(text),
            NnlmTokenizerKind::CharBert => self.encode_char_bert(text),
            NnlmTokenizerKind::WordPiece => self.encode_wordpiece(text),
        }
    }

    fn encode_byte_bpe(&self, text: &str) -> Vec<u32> {
        let mut out = Vec::new();
        for piece in pretokenize_byte_bpe(text) {
            let mut ids: Vec<u32> = piece
                .as_bytes()
                .iter()
                .map(|&b| self.byte_to_id[b as usize])
                .collect();
            self.bpe_merge(&mut ids);
            out.extend(ids);
        }
        out
    }

    fn bpe_merge(&self, ids: &mut Vec<u32>) {
        while ids.len() > 1 {
            let mut best: Option<(u32, u32, u32)> = None;
            for w in ids.windows(2) {
                let key = ((w[0] as u64) << 32) | w[1] as u64;
                if let Some(&(rank, _new_id)) = self.merges.get(&key) {
                    if best.is_none_or(|(br, _, _)| rank < br) {
                        best = Some((rank, w[0], w[1]));
                    }
                }
            }
            let Some((_, a, b)) = best else { break };
            let Some(&(_, new_id)) = self.merges.get(&(((a as u64) << 32) | b as u64)) else {
                break;
            };
            let mut merged = Vec::with_capacity(ids.len());
            let mut i = 0;
            while i < ids.len() {
                if i + 1 < ids.len() && ids[i] == a && ids[i + 1] == b {
                    merged.push(new_id);
                    i += 2;
                } else {
                    merged.push(ids[i]);
                    i += 1;
                }
            }
            *ids = merged;
        }
    }

    fn encode_char_bert(&self, text: &str) -> Vec<u32> {
        let unk = self.unk_id();
        text.chars()
            .map(|ch| {
                self.char_to_id
                    .get(&ch)
                    .or_else(|| {
                        let lower = ch.to_lowercase().next().unwrap_or(ch);
                        self.char_to_id.get(&lower)
                    })
                    .copied()
                    .unwrap_or(unk)
            })
            .collect()
    }

    fn encode_wordpiece(&self, text: &str) -> Vec<u32> {
        let mut out = Vec::new();
        let mut word = String::new();
        for ch in text.chars() {
            if ch == '\0' || ch == '\u{FFFD}' || is_bert_control(ch) {
                continue;
            }
            if ch.is_whitespace() {
                self.flush_wordpiece_word(&mut word, &mut out);
                continue;
            }
            if is_bert_chinese_char(ch) || is_bert_punctuation(ch) {
                self.flush_wordpiece_word(&mut word, &mut out);
                let mut single = [0u8; 4];
                self.wordpiece_word(ch.encode_utf8(&mut single), &mut out);
                continue;
            }
            word.push(ch);
        }
        self.flush_wordpiece_word(&mut word, &mut out);
        out
    }

    fn flush_wordpiece_word(&self, word: &mut String, out: &mut Vec<u32>) {
        if !word.is_empty() {
            self.wordpiece_word(word, out);
            word.clear();
        }
    }

    fn wordpiece_word(&self, word: &str, out: &mut Vec<u32>) {
        let unk = self.unk_id();
        let chars: Vec<char> = word.chars().collect();
        if chars.len() > WORDPIECE_MAX_INPUT_CHARS {
            out.push(unk);
            return;
        }
        let mut start = 0usize;
        let mut sub_ids = Vec::new();
        let mut candidate = String::new();
        while start < chars.len() {
            let mut end = chars.len();
            let mut matched: Option<(usize, u32)> = None;
            while end > start {
                candidate.clear();
                if start > 0 {
                    candidate.push_str("##");
                }
                for ch in &chars[start..end] {
                    candidate.push(*ch);
                }
                if let Some(&id) = self.word_vocab.get(candidate.as_str()) {
                    matched = Some((end, id));
                    break;
                }
                end -= 1;
            }
            match matched {
                Some((next, id)) => {
                    sub_ids.push(id);
                    start = next;
                }
                None => {
                    out.push(unk);
                    return;
                }
            }
        }
        out.extend(sub_ids);
    }
}

fn is_letter(c: char) -> bool {
    c.is_alphabetic()
}

const BERT_CONTROL_RANGES: &[(u32, u32)] = &[
    (0xAD, 0xAD),
    (0x600, 0x605),
    (0x61C, 0x61C),
    (0x6DD, 0x6DD),
    (0x70F, 0x70F),
    (0x890, 0x891),
    (0x8E2, 0x8E2),
    (0x180E, 0x180E),
    (0x200B, 0x200F),
    (0x202A, 0x202E),
    (0x2060, 0x2064),
    (0x2066, 0x206F),
    (0xD800, 0xF8FF),
    (0xFEFF, 0xFEFF),
    (0xFFF9, 0xFFFB),
    (0x110BD, 0x110BD),
    (0x110CD, 0x110CD),
    (0x13430, 0x1343F),
    (0x1BCA0, 0x1BCA3),
    (0x1D173, 0x1D17A),
    (0xE0001, 0xE0001),
    (0xE0020, 0xE007F),
    (0xF0000, 0xFFFFD),
    (0x100000, 0x10FFFD),
];

const BERT_PUNCT_RANGES: &[(u32, u32)] = &[
    (0x21, 0x23), (0x25, 0x2A), (0x2C, 0x2F), (0x3A, 0x3B), (0x3F, 0x40), (0x5B, 0x5D),
    (0x5F, 0x5F), (0x7B, 0x7B), (0x7D, 0x7D), (0xA1, 0xA1), (0xA7, 0xA7), (0xAB, 0xAB),
    (0xB6, 0xB7), (0xBB, 0xBB), (0xBF, 0xBF), (0x37E, 0x37E), (0x387, 0x387), (0x55A, 0x55F),
    (0x589, 0x58A), (0x5BE, 0x5BE), (0x5C0, 0x5C0), (0x5C3, 0x5C3), (0x5C6, 0x5C6), (0x5F3, 0x5F4),
    (0x609, 0x60A), (0x60C, 0x60D), (0x61B, 0x61B), (0x61D, 0x61F), (0x66A, 0x66D), (0x6D4, 0x6D4),
    (0x700, 0x70D), (0x7F7, 0x7F9), (0x830, 0x83E), (0x85E, 0x85E), (0x964, 0x965), (0x970, 0x970),
    (0x9FD, 0x9FD), (0xA76, 0xA76), (0xAF0, 0xAF0), (0xC77, 0xC77), (0xC84, 0xC84), (0xDF4, 0xDF4),
    (0xE4F, 0xE4F), (0xE5A, 0xE5B), (0xF04, 0xF12), (0xF14, 0xF14), (0xF3A, 0xF3D), (0xF85, 0xF85),
    (0xFD0, 0xFD4), (0xFD9, 0xFDA), (0x104A, 0x104F), (0x10FB, 0x10FB), (0x1360, 0x1368), (0x1400, 0x1400),
    (0x166E, 0x166E), (0x169B, 0x169C), (0x16EB, 0x16ED), (0x1735, 0x1736), (0x17D4, 0x17D6), (0x17D8, 0x17DA),
    (0x1800, 0x180A), (0x1944, 0x1945), (0x1A1E, 0x1A1F), (0x1AA0, 0x1AA6), (0x1AA8, 0x1AAD), (0x1B4E, 0x1B4F),
    (0x1B5A, 0x1B60), (0x1B7D, 0x1B7F), (0x1BFC, 0x1BFF), (0x1C3B, 0x1C3F), (0x1C7E, 0x1C7F), (0x1CC0, 0x1CC7),
    (0x1CD3, 0x1CD3), (0x2010, 0x2027), (0x2030, 0x2043), (0x2045, 0x2051), (0x2053, 0x205E), (0x207D, 0x207E),
    (0x208D, 0x208E), (0x2308, 0x230B), (0x2329, 0x232A), (0x2768, 0x2775), (0x27C5, 0x27C6), (0x27E6, 0x27EF),
    (0x2983, 0x2998), (0x29D8, 0x29DB), (0x29FC, 0x29FD), (0x2CF9, 0x2CFC), (0x2CFE, 0x2CFF), (0x2D70, 0x2D70),
    (0x2E00, 0x2E2E), (0x2E30, 0x2E4F), (0x2E52, 0x2E5D), (0x3001, 0x3003), (0x3008, 0x3011), (0x3014, 0x301F),
    (0x3030, 0x3030), (0x303D, 0x303D), (0x30A0, 0x30A0), (0x30FB, 0x30FB), (0xA4FE, 0xA4FF), (0xA60D, 0xA60F),
    (0xA673, 0xA673), (0xA67E, 0xA67E), (0xA6F2, 0xA6F7), (0xA874, 0xA877), (0xA8CE, 0xA8CF), (0xA8F8, 0xA8FA),
    (0xA8FC, 0xA8FC), (0xA92E, 0xA92F), (0xA95F, 0xA95F), (0xA9C1, 0xA9CD), (0xA9DE, 0xA9DF), (0xAA5C, 0xAA5F),
    (0xAADE, 0xAADF), (0xAAF0, 0xAAF1), (0xABEB, 0xABEB), (0xFD3E, 0xFD3F), (0xFE10, 0xFE19), (0xFE30, 0xFE52),
    (0xFE54, 0xFE61), (0xFE63, 0xFE63), (0xFE68, 0xFE68), (0xFE6A, 0xFE6B), (0xFF01, 0xFF03), (0xFF05, 0xFF0A),
    (0xFF0C, 0xFF0F), (0xFF1A, 0xFF1B), (0xFF1F, 0xFF20), (0xFF3B, 0xFF3D), (0xFF3F, 0xFF3F), (0xFF5B, 0xFF5B),
    (0xFF5D, 0xFF5D), (0xFF5F, 0xFF65), (0x10100, 0x10102), (0x1039F, 0x1039F), (0x103D0, 0x103D0), (0x1056F, 0x1056F),
    (0x10857, 0x10857), (0x1091F, 0x1091F), (0x1093F, 0x1093F), (0x10A50, 0x10A58), (0x10A7F, 0x10A7F), (0x10AF0, 0x10AF6),
    (0x10B39, 0x10B3F), (0x10B99, 0x10B9C), (0x10D6E, 0x10D6E), (0x10EAD, 0x10EAD), (0x10F55, 0x10F59), (0x10F86, 0x10F89),
    (0x11047, 0x1104D), (0x110BB, 0x110BC), (0x110BE, 0x110C1), (0x11140, 0x11143), (0x11174, 0x11175), (0x111C5, 0x111C8),
    (0x111CD, 0x111CD), (0x111DB, 0x111DB), (0x111DD, 0x111DF), (0x11238, 0x1123D), (0x112A9, 0x112A9), (0x113D4, 0x113D5),
    (0x113D7, 0x113D8), (0x1144B, 0x1144F), (0x1145A, 0x1145B), (0x1145D, 0x1145D), (0x114C6, 0x114C6), (0x115C1, 0x115D7),
    (0x11641, 0x11643), (0x11660, 0x1166C), (0x116B9, 0x116B9), (0x1173C, 0x1173E), (0x1183B, 0x1183B), (0x11944, 0x11946),
    (0x119E2, 0x119E2), (0x11A3F, 0x11A46), (0x11A9A, 0x11A9C), (0x11A9E, 0x11AA2), (0x11B00, 0x11B09), (0x11BE1, 0x11BE1),
    (0x11C41, 0x11C45), (0x11C70, 0x11C71), (0x11EF7, 0x11EF8), (0x11F43, 0x11F4F), (0x11FFF, 0x11FFF), (0x12470, 0x12474),
    (0x12FF1, 0x12FF2), (0x16A6E, 0x16A6F), (0x16AF5, 0x16AF5), (0x16B37, 0x16B3B), (0x16B44, 0x16B44), (0x16D6D, 0x16D6F),
    (0x16E97, 0x16E9A), (0x16FE2, 0x16FE2), (0x1BC9F, 0x1BC9F), (0x1DA87, 0x1DA8B), (0x1E5FF, 0x1E5FF), (0x1E95E, 0x1E95F),
];

fn range_contains(ranges: &[(u32, u32)], cp: u32) -> bool {
    ranges
        .binary_search_by(|&(lo, hi)| {
            if cp < lo {
                std::cmp::Ordering::Greater
            } else if cp > hi {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

fn is_bert_control(ch: char) -> bool {
    if matches!(ch, '\t' | '\n' | '\r') {
        return false;
    }
    ch.is_control() || range_contains(BERT_CONTROL_RANGES, ch as u32)
}

fn is_bert_chinese_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x4E00..=0x9FFF
            | 0x3400..=0x4DBF
            | 0x20000..=0x2A6DF
            | 0x2A700..=0x2B73F
            | 0x2B740..=0x2B81F
            | 0x2B820..=0x2CEAF
            | 0xF900..=0xFAFF
            | 0x2F800..=0x2FA1F
    )
}

fn is_bert_punctuation(ch: char) -> bool {
    if ch.is_ascii() {
        return ch.is_ascii_punctuation();
    }
    range_contains(BERT_PUNCT_RANGES, ch as u32)
}

fn is_number(c: char) -> bool {
    c.is_numeric()
}

fn is_space(c: char) -> bool {
    c.is_whitespace()
}

fn pretokenize_byte_bpe(text: &str) -> Vec<String> {
    const CONTRACTIONS: [&str; 7] = ["'re", "'ve", "'ll", "'s", "'t", "'m", "'d"];
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut pieces = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        let start = chars[i].0;
        let c = chars[i].1;

        if c == '\'' {
            let rest = &text[start..];
            if let Some(suf) = CONTRACTIONS.iter().find(|s| rest.starts_with(**s)) {
                let end = start + suf.len();
                pieces.push(text[start..end].to_string());
                let consumed = suf.chars().count();
                i += consumed;
                continue;
            }
        }

        let lead_space = c == ' ' && i + 1 < chars.len();
        let j = if lead_space { i + 1 } else { i };
        if j < chars.len() {
            let nc = chars[j].1;
            let class = if is_letter(nc) {
                0u8
            } else if is_number(nc) {
                1u8
            } else if !is_space(nc) {
                2u8
            } else {
                3u8
            };
            if class != 3 {
                let mut k = j + 1;
                while k < chars.len() {
                    let ch = chars[k].1;
                    let ok = match class {
                        0 => is_letter(ch),
                        1 => is_number(ch),
                        _ => !is_space(ch) && !is_letter(ch) && !is_number(ch),
                    };
                    if !ok {
                        break;
                    }
                    k += 1;
                }
                let end = chars[k - 1].0 + chars[k - 1].1.len_utf8();
                pieces.push(text[start..end].to_string());
                i = k;
                continue;
            }
        }

        if is_space(c) {
            let mut k = i + 1;
            while k < chars.len() && is_space(chars[k].1) {
                k += 1;
            }
            if k == chars.len() {
                let end = chars[k - 1].0 + chars[k - 1].1.len_utf8();
                pieces.push(text[start..end].to_string());
                i = k;
                continue;
            }
            if k - i >= 2 {
                let emit_end = chars[k - 1].0;
                pieces.push(text[start..emit_end].to_string());
                i = k - 1;
                continue;
            }
            let end = chars[i].0 + chars[i].1.len_utf8();
            pieces.push(text[start..end].to_string());
            i = k;
            continue;
        }

        let end = start + c.len_utf8();
        pieces.push(text[start..end].to_string());
        i += 1;
    }
    pieces
}

struct CachedSession {
    model: Option<crate::ModelSession>,
    last_use: std::time::Instant,
    failed: bool,
}

pub struct NnlmModel {
    meta: NnlmMeta,
    tokenizer: NnlmTokenizer,
    intra: usize,
    session: Mutex<CachedSession>,
    graph_path: PathBuf,
    source_path: PathBuf,
}

impl NnlmModel {
    pub fn model_present<P: AsRef<Path>>(dir: P) -> bool {
        dir.as_ref().join(NNLM_META_FILE).is_file()
    }

    pub fn try_open_dir<P: AsRef<Path>>(dir: P, threads: usize) -> Option<Self> {
        Self::open_dir(dir, threads).ok()
    }

    /// Env `TJ_NNLM_DIR` overrides the package ladder; `TJ_DISABLE_NNLM=1` disables entirely.
    /// Default order: `data_dir/neural/tons`, `data_dir/tons`, legacy `data_dir/neural`.
    pub fn try_open_from_data_dir(data_dir: &Path, threads: usize) -> Option<Self> {
        Self::discover(data_dir, threads, false)
    }

    /// The desktop worker opens the graph on its first actual scoring request.
    pub fn lazy_from_data_dir(data_dir: &Path, threads: usize) -> Option<Self> {
        Self::discover(data_dir, threads, true)
    }

    fn discover(data_dir: &Path, threads: usize, lazy: bool) -> Option<Self> {
        if std::env::var("TJ_DISABLE_NNLM").ok().as_deref() == Some("1") {
            return None;
        }
        if let Some(env_dir) = std::env::var_os("TJ_NNLM_DIR") {
            let p = PathBuf::from(env_dir);
            if let Some(m) = Self::from_dir(&p, threads, lazy).ok() {
                return Some(m);
            }
        }
        for dir in [
            data_dir.join("neural").join("tons"),
            data_dir.join("tons"),
            data_dir.join("neural"),
        ] {
            if let Some(m) = Self::from_dir(&dir, threads, lazy).ok() {
                return Some(m);
            }
        }
        None
    }

    pub fn open_dir<P: AsRef<Path>>(dir: P, threads: usize) -> Result<Self, LmError> {
        Self::from_dir(dir.as_ref(), threads, false)
    }

    fn from_dir(dir: &Path, threads: usize, lazy: bool) -> Result<Self, LmError> {
        let meta_path = dir.join(NNLM_META_FILE);
        let meta_txt = std::fs::read_to_string(&meta_path)?;
        let mut meta: NnlmMeta = serde_json::from_str(&meta_txt)
            .map_err(|e| LmError::InvalidFormat(format!("invalid nnlm.json: {e}")))?;
        if meta.format != "tj-nnlm-v1" {
            return Err(LmError::InvalidFormat(format!(
                "unsupported nnlm format: {}",
                meta.format
            )));
        }
        if meta.vocab_size == 0 {
            return Err(LmError::InvalidFormat("nnlm vocab_size is zero".into()));
        }
        if meta.max_context_tokens == 0 {
            meta.max_context_tokens = 128;
        }
        if meta.max_candidate_tokens == 0 {
            meta.max_candidate_tokens = 48;
        }
        let tokenizer_file = if meta.tokenizer_file.is_empty() {
            "nnlm_tokenizer.bin"
        } else {
            meta.tokenizer_file.as_str()
        };
        let tokenizer = NnlmTokenizer::from_file(&dir.join(tokenizer_file))?;
        if tokenizer.max_id() as usize >= meta.vocab_size {
            return Err(LmError::InvalidFormat(format!(
                "tokenizer max id {} >= vocab_size {}",
                tokenizer.max_id(),
                meta.vocab_size
            )));
        }

        let graph_name = if meta.graph.is_empty() {
            "nnlm_step.ort"
        } else {
            meta.graph.as_str()
        };
        let fallback_name = if meta.onnx_fallback.is_empty() {
            "nnlm_fp32.onnx"
        } else {
            meta.onnx_fallback.as_str()
        };
        let mut graph_path = dir.join(graph_name);
        let mut source_path = dir.join(fallback_name);
        if !source_path.is_file() {
            if graph_path.is_file() {
                source_path = graph_path.clone();
            } else {
                return Err(LmError::InvalidFormat(format!(
                    "missing nnlm graph files in {}",
                    dir.display()
                )));
            }
        }
        if !graph_path.is_file() {
            graph_path = source_path.clone();
        }

        let env_threads = std::env::var("TJ_NNLM_THREADS")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|&v| v > 0);
        let intra = env_threads
            .unwrap_or_else(|| threads.clamp(1, 2))
            .clamp(1, 8);
        let session = if lazy { None } else {
            Some(Self::open_graph(&source_path, &graph_path, intra)?)
        };

        Ok(Self {
            meta,
            tokenizer,
            intra,
            session: Mutex::new(CachedSession {
                model: session, last_use: std::time::Instant::now(), failed: false,
            }),
            graph_path,
            source_path,
        })
    }

    #[inline]
    pub fn meta(&self) -> &NnlmMeta {
        &self.meta
    }

    #[inline]
    pub fn tokenizer(&self) -> &NnlmTokenizer {
        &self.tokenizer
    }

    #[inline]
    pub fn intra_threads(&self) -> usize {
        self.intra
    }

    #[inline]
    pub fn graph_path(&self) -> &Path {
        &self.graph_path
    }

    #[inline]
    pub fn source_path(&self) -> &Path {
        &self.source_path
    }

    fn open_graph(source_path: &Path, graph_path: &Path, intra: usize) -> Result<crate::ModelSession, LmError> {
        let dir = graph_path.parent().unwrap_or(Path::new("."));
        let env = crate::neural::ensure_ort_env(dir)?;
        let builder = Session::builder(env)
            .map_err(|e| LmError::InvalidFormat(format!("ort builder error: {e}")))?
            .with_execution_providers([ort::ep::CPU::default().with_arena_allocator(true).build()])
            .map_err(|e| LmError::InvalidFormat(format!("ort cpu allocator: {e}")))?
            .with_intra_threads(intra)
            .map_err(|e| LmError::InvalidFormat(format!("ort intra_threads error: {e}")))?
            .with_inter_threads(1)
            .map_err(|e| LmError::InvalidFormat(format!("ort inter_threads error: {e}")))?
            .with_config_entry("session.intra_op.allow_spinning", "0")
            .map_err(|e| LmError::InvalidFormat(format!("ort intra_op config error: {e}")))?
            .with_config_entry("session.inter_op.allow_spinning", "0")
            .map_err(|e| LmError::InvalidFormat(format!("ort inter_op config error: {e}")))?;
        let session = crate::ModelSession::open(builder, source_path, Some(graph_path))
            .map_err(|e| {
                LmError::InvalidFormat(format!(
                    "ort load {} failed: {e}",
                    graph_path.display()
                ))
            })?;

        Ok(session)
    }

    fn active_session(&self) -> Option<std::sync::MutexGuard<'_, CachedSession>> {
        let mut state = self.session.lock().ok()?;
        if state.model.is_none() {
            if state.failed && state.last_use.elapsed() < std::time::Duration::from_secs(60) {
                return None;
            }
            state.model = Self::open_graph(&self.source_path, &self.graph_path, self.intra).ok();
            state.failed = state.model.is_none();
        }
        state.last_use = std::time::Instant::now();
        state.model.as_ref()?;
        Some(state)
    }

    /// Never wait on a running inference or hold the cache lock while freeing ORT.
    pub fn release_if_idle(&self, idle: std::time::Duration) -> bool {
        let Ok(mut state) = self.session.try_lock() else { return false };
        if state.last_use.elapsed() < idle { return false }
        let old = state.model.take();
        drop(state);
        old.is_some()
    }

    pub fn is_mapped(&self) -> bool {
        self.session.lock().is_ok_and(|s| s.model.as_ref().is_some_and(|m| m.is_mapped()))
    }

    fn encode_text(&self, text: &str) -> Vec<u32> {
        if self.meta.do_lower_case {
            let lower: Cow<'_, str> = Cow::Owned(text.to_lowercase());
            self.tokenizer.encode(&lower)
        } else {
            self.tokenizer.encode(text)
        }
    }

    fn context_ids(&self, context: &str) -> Vec<u32> {
        let mut ids = self.encode_text(context);
        let max_ctx = self.meta.max_context_tokens.max(1);
        if ids.len() > max_ctx {
            ids.drain(..ids.len() - max_ctx);
        }
        ids
    }

    /// Length-normalized sequence log-prob (`sum log p / token_count`) for each candidate
    /// conditioned on `context`, matching `experiments/nnlm/eval_offline.py`.
    pub fn score_candidates<T: AsRef<str>>(
        &self,
        context: &str,
        candidates: &[T],
    ) -> Option<Vec<NnlmScore>> {
        if candidates.is_empty() {
            return Some(Vec::new());
        }
        let ctx_ids = self.context_ids(context);
        let prefix: Vec<u32> = if ctx_ids.is_empty() {
            vec![self.tokenizer.fallback_prefix_id()]
        } else {
            Vec::new()
        };
        let max_cand = self.meta.max_candidate_tokens.max(1);
        let mut results = vec![NnlmScore::EMPTY; candidates.len()];
        let mut items: Vec<(usize, Vec<u32>)> = Vec::with_capacity(candidates.len());
        for (idx, cand) in candidates.iter().enumerate() {
            let mut ids = self.encode_text(cand.as_ref());
            if ids.is_empty() {
                continue;
            }
            if ids.len() > max_cand {
                ids.drain(..ids.len() - max_cand);
            }
            items.push((idx, ids));
        }
        if items.is_empty() {
            return Some(results);
        }

        let mut cached = self.active_session()?;
        let guard = cached.model.as_mut()?;
        let c_start = prefix.len() + ctx_ids.len();
        let mut start = 0usize;
        while start < items.len() {
            let mut end = start + 1;
            let mut max_k = items[start].1.len();
            while end < items.len() && end - start < SCORE_BATCH_MAX {
                let k = items[end].1.len();
                let new_max = max_k.max(k);
                if new_max > SCORE_BATCH_MAX_K {
                    break;
                }
                max_k = new_max;
                end += 1;
            }
            let bsz = end - start;
            let mut rows: Vec<Vec<u32>> = Vec::with_capacity(bsz);
            let mut max_s = 0usize;
            for (_, cand_ids) in &items[start..end] {
                let mut seq = Vec::with_capacity(c_start + cand_ids.len());
                seq.extend_from_slice(&prefix);
                seq.extend_from_slice(&ctx_ids);
                seq.extend_from_slice(cand_ids);
                max_s = max_s.max(seq.len());
                rows.push(seq);
            }
            let mut input_ids = vec![0i64; bsz * max_s];
            let mut attention_mask = vec![0i64; bsz * max_s];
            let mut logit_positions = vec![0i64; bsz * max_k];
            for (b, seq) in rows.iter().enumerate() {
                let base = b * max_s;
                for (s, &id) in seq.iter().enumerate() {
                    input_ids[base + s] = id as i64;
                    attention_mask[base + s] = 1;
                }
                let n = items[start + b].1.len();
                let pbase = b * max_k;
                for j in 0..n {
                    logit_positions[pbase + j] = (c_start + j - 1) as i64;
                }
            }

            let t_ids = Tensor::from_array((vec![bsz, max_s], input_ids)).ok()?;
            let t_mask = Tensor::from_array((vec![bsz, max_s], attention_mask)).ok()?;
            let t_pos = Tensor::from_array((vec![bsz, max_k], logit_positions)).ok()?;
            let outputs = guard
                .run(ort::inputs![
                    "input_ids" => t_ids,
                    "attention_mask" => t_mask,
                    "logit_positions" => t_pos,
                ])
                .ok()?;
            let (shape, logits) = outputs["logits"].try_extract_tensor::<f32>().ok()?;
            let vocab = shape.get(2).map(|&v| v as usize).unwrap_or(self.meta.vocab_size);
            if vocab == 0 || logits.len() < bsz * max_k * vocab {
                return None;
            }
            for b in 0..bsz {
                let (orig_idx, cand_ids) = &items[start + b];
                let mut sum = 0f64;
                let mut count = 0usize;
                for (j, &target) in cand_ids.iter().enumerate() {
                    if target as usize >= vocab {
                        return None;
                    }
                    let base = ((b * max_k) + j) * vocab;
                    let row = &logits[base..base + vocab];
                    let max_v = row.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                    if !max_v.is_finite() {
                        continue;
                    }
                    let mut sum_exp = 0f64;
                    for &v in row {
                        sum_exp += ((v - max_v) as f64).exp();
                    }
                    let lse = max_v as f64 + sum_exp.ln();
                    let lp = row[target as usize] as f64 - lse;
                    sum += lp;
                    count += 1;
                }
                if count > 0 {
                    results[*orig_idx] = NnlmScore {
                        log_prob: sum as f32,
                        norm_score: (sum / count as f64) as f32,
                        token_count: count as u32,
                    };
                }
            }
            start = end;
        }
        Some(results)
    }

    /// Top-k next-token log-probabilities after `context` (used for optional token-level generation).
    pub fn next_logits(&self, context: &str, top_k: usize) -> Option<Vec<NnlmTokenLogit>> {
        let top_k = top_k.min(self.meta.vocab_size);
        if top_k == 0 {
            return Some(Vec::new());
        }
        let ctx_ids = self.context_ids(context);
        let mut seq = Vec::new();
        if ctx_ids.is_empty() {
            seq.push(self.tokenizer.fallback_prefix_id());
        } else {
            seq.extend_from_slice(&ctx_ids);
        }
        let pos = seq.len().checked_sub(1)?;
        let seq_len = seq.len();
        let ids: Vec<i64> = seq.into_iter().map(|v| v as i64).collect();
        let t_ids = Tensor::from_array((vec![1usize, seq_len], ids)).ok()?;
        let t_mask = Tensor::from_array((vec![1usize, seq_len], vec![1i64; seq_len])).ok()?;
        let t_pos = Tensor::from_array((vec![1usize, 1usize], vec![pos as i64])).ok()?;
        let mut cached = self.active_session()?;
        let guard = cached.model.as_mut()?;
        let outputs = guard
            .run(ort::inputs![
                "input_ids" => t_ids,
                "attention_mask" => t_mask,
                "logit_positions" => t_pos,
            ])
            .ok()?;
        let (shape, logits) = outputs["logits"].try_extract_tensor::<f32>().ok()?;
        let vocab = shape.get(2).map(|&v| v as usize).unwrap_or(self.meta.vocab_size);
        if vocab == 0 || logits.len() < vocab {
            return None;
        }
        let row = &logits[..vocab];
        let max_v = row.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let mut sum_exp = 0f64;
        for &v in row {
            sum_exp += ((v - max_v) as f64).exp();
        }
        let lse = max_v as f64 + sum_exp.ln();
        let mut ranked: Vec<NnlmTokenLogit> = row
            .iter()
            .enumerate()
            .map(|(i, &v)| NnlmTokenLogit {
                token_id: i as u32,
                log_prob: (v as f64 - lse) as f32,
            })
            .collect();
        ranked.sort_by(|a, b| {
            b.log_prob
                .partial_cmp(&a.log_prob)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        ranked.truncate(top_k);
        Some(ranked)
    }
}

impl crate::slow_path::SlowScorer for NnlmModel {
    fn score_batch(
        &self,
        context: &str,
        candidates: &[String],
    ) -> Option<Vec<Option<f32>>> {
        let scores = self.score_candidates(context, candidates)?;
        Some(
            scores
                .into_iter()
                .map(|s| {
                    if s.is_valid() {
                        Some(s.norm_score)
                    } else {
                        None
                    }
                })
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_tokenizer_bytes(
        kind: u8,
        specials: [i64; 4],
        byte_table: &[i64; 256],
        merges: &[(u32, u32, u32)],
        entries: &[(u32, &[u8])],
    ) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(NNLM_TOKENIZER_MAGIC);
        out.push(kind);
        out.extend_from_slice(&[0, 0, 0]);
        out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        for v in specials {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for v in byte_table {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&(merges.len() as u32).to_le_bytes());
        for &(a, b, c) in merges {
            out.extend_from_slice(&a.to_le_bytes());
            out.extend_from_slice(&b.to_le_bytes());
            out.extend_from_slice(&c.to_le_bytes());
        }
        for (id, raw) in entries {
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
            out.extend_from_slice(raw);
        }
        out
    }

    #[test]
    fn byte_bpe_tokenizer_merges_and_pretokenizes() {
        let mut byte_table = [2i64; 256];
        byte_table[b'a' as usize] = 10;
        byte_table[b'b' as usize] = 11;
        byte_table[b' ' as usize] = 13;
        let entries: &[(u32, &[u8])] = &[
            (0, b"<pad>"),
            (1, b"<eos>"),
            (2, b"<unk>"),
            (10, b"a"),
            (11, b"b"),
            (12, b"ab"),
            (13, b"_"),
        ];
        let bytes = build_tokenizer_bytes(
            1,
            [1, 1, 0, 2],
            &byte_table,
            &[(10, 11, 12)],
            entries,
        );
        let tok = NnlmTokenizer::from_bytes(&bytes).unwrap();
        assert_eq!(tok.kind(), NnlmTokenizerKind::ByteBpe);
        assert_eq!(tok.encode("ab"), vec![12]);
        assert_eq!(tok.encode("ba"), vec![11, 10]);
        assert_eq!(tok.encode("a  b"), vec![10, 13, 13, 11]);
        assert_eq!(tok.encode("ab ab"), vec![12, 13, 12]);
        assert_eq!(pretokenize_byte_bpe("a  b"), vec!["a", " ", " b"]);
        assert_eq!(pretokenize_byte_bpe("  多个   空格  "), vec![" ", " 多个", "  ", " 空格", "  "]);
        assert_eq!(pretokenize_byte_bpe("don't"), vec!["don", "'t"]);
        assert_eq!(pretokenize_byte_bpe("DON'T"), vec!["DON", "'", "T"]);
        assert_eq!(pretokenize_byte_bpe("a\nb"), vec!["a", "\n", "b"]);
        assert_eq!(tok.fallback_prefix_id(), 1);
    }

    #[test]
    fn char_bert_tokenizer_direct_lookup() {
        let byte_table = [-1i64; 256];
        let entries: &[(u32, &[u8])] = &[
            (0, b"<pad>"),
            (1, b"</s>"),
            (2, b"<unk>"),
            (3, "你".as_bytes()),
            (4, "好".as_bytes()),
            (5, b"a"),
        ];
        let bytes = build_tokenizer_bytes(0, [1, 1, 0, 2], &byte_table, &[], entries);
        let tok = NnlmTokenizer::from_bytes(&bytes).unwrap();
        assert_eq!(tok.kind(), NnlmTokenizerKind::CharBert);
        assert_eq!(tok.encode("你好x"), vec![3, 4, 2]);
        assert_eq!(tok.encode("A你"), vec![5, 3]);
        assert_eq!(tok.encode("a"), vec![5]);
    }

    #[test]
    fn wordpiece_tokenizer_splits_matches_and_emits_unk() {
        let byte_table = [-1i64; 256];
        let entries: &[(u32, &[u8])] = &[
            (0, b"[PAD]"),
            (100, b"[UNK]"),
            (3, "你".as_bytes()),
            (4, "好".as_bytes()),
            (5, b"hello"),
            (6, b"world"),
            (7, b"##s"),
            (8, b","),
            (9, b"ab"),
        ];
        let bytes = build_tokenizer_bytes(2, [-1, -1, 0, 100], &byte_table, &[], entries);
        let tok = NnlmTokenizer::from_bytes(&bytes).unwrap();
        assert_eq!(tok.kind(), NnlmTokenizerKind::WordPiece);
        assert_eq!(tok.fallback_prefix_id(), 0);
        assert_eq!(tok.encode("你好hello world"), vec![3, 4, 5, 6]);
        assert_eq!(tok.encode("hellos"), vec![5, 7]);
        assert_eq!(tok.encode("hellox"), vec![100]);
        assert_eq!(tok.encode("hello,world"), vec![5, 8, 6]);
        assert_eq!(tok.encode("  hello\n\t世界  "), vec![5, 100, 100]);
        assert_eq!(tok.encode("a\u{200B}b"), vec![9]);
        assert_eq!(tok.encode("ab\u{0000}\u{FFFD}"), vec![9]);
        assert_eq!(tok.encode("😀"), vec![100]);
        let long = "a".repeat(WORDPIECE_MAX_INPUT_CHARS + 1);
        assert_eq!(tok.encode(&long), vec![100]);
    }

    #[test]
    fn optional_package_scores_candidates() {
        let Ok(dir) = std::env::var("TJ_NNLM_TEST_DIR") else {
            return;
        };
        let model = NnlmModel::open_dir(&dir, 2).unwrap();
        assert_eq!(model.intra_threads(), 2);
        let scores = model
            .score_candidates("今天天气", &["不错".to_string(), "很好".to_string()])
            .unwrap();
        assert_eq!(scores.len(), 2);
        for s in &scores {
            assert!(s.is_valid(), "invalid score: {s:?}");
            assert!(s.norm_score < 0.0 && s.norm_score > -100.0);
        }
        let next = model.next_logits("今天天气", 3).unwrap();
        assert_eq!(next.len(), 3);
        assert!(next[0].log_prob >= next[1].log_prob);
        assert!(next[1].log_prob >= next[2].log_prob);
    }

    #[test]
    fn optional_data_dir_discovers_tons_package() {
        let Ok(dir) = std::env::var("TJ_NNLM_DATA_DIR") else {
            return;
        };
        let model = NnlmModel::try_open_from_data_dir(Path::new(&dir), 2).expect("discover tons");
        assert_eq!(model.meta().name, "tons");
        assert_eq!(model.tokenizer().kind(), NnlmTokenizerKind::WordPiece);
        assert!(model.is_mapped());
        assert!(!model.release_if_idle(std::time::Duration::from_secs(120)));
        assert!(model.release_if_idle(std::time::Duration::ZERO));
        assert!(!model.is_mapped());
        let model = NnlmModel::lazy_from_data_dir(Path::new(&dir), 2).unwrap();
        assert!(!model.is_mapped());
        let scores = model
            .score_candidates("今天天气", &["不错".to_string(), "很好".to_string()])
            .unwrap();
        assert_eq!(scores.len(), 2);
        assert!(scores.iter().all(|s| s.is_valid()));
        assert!(model.is_mapped());
        let busy = model.session.lock().unwrap();
        assert!(!model.release_if_idle(std::time::Duration::ZERO));
        drop(busy);
        assert!(model.release_if_idle(std::time::Duration::ZERO));
        assert!(!model.release_if_idle(std::time::Duration::ZERO));
        assert!(model.next_logits("今天天气", 3).is_some());
        assert!(model.is_mapped());
    }

    #[test]
    fn golden_vectors_match_exported_tokenizer() {
        let Ok(dir) = std::env::var("TJ_NNLM_GOLDEN_DIR") else {
            return;
        };
        let dir = PathBuf::from(dir);
        let tok = NnlmTokenizer::from_file(&dir.join("nnlm_tokenizer.bin")).unwrap();
        let golden_path = dir.join("tokenizer_golden.jsonl");
        let txt = std::fs::read_to_string(&golden_path).unwrap();
        for (line_no, line) in txt.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let row: serde_json::Value = serde_json::from_str(line).unwrap();
            let text = row["text"].as_str().unwrap();
            let want: Vec<u32> = row["ids"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_u64().unwrap() as u32)
                .collect();
            let got = tok.encode(text);
            assert_eq!(got, want, "token mismatch at line {}: {text:?}", line_no + 1);
        }
    }
}
