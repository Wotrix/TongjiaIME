pub mod builder;
pub mod format;
pub mod reader;

/// 两字母简拼的索引容量，供解码器按前文补充匹配。
pub const CONTEXT_JIANPIN_LIMIT: usize = 128;

pub use builder::{DictBuildInput, DictBuilder, RawCharItem, RawEnglishItem, RawPhraseItem, RawSymbolItem};
pub use format::{DictError, TJDICT_MAGIC, TJDICT_VERSION};
pub use reader::{CharHit, EnglishHit, InitialCharEntry, JianpinHit, PhraseHit, TjDict};
