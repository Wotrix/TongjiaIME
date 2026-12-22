use thiserror::Error;

pub const TJDICT_MAGIC: [u8; 8] = *b"TJDICT01";
pub const TJDICT_VERSION: u32 = 1;
pub const HEADER_SIZE: usize = 64;
pub const SECTION_DESC_SIZE: usize = 32;
pub const CHAR_BUCKET_SLOTS: usize = 512;
pub const PREFIX_LUT_SLOTS: usize = 27 * 27; // 729: [a-z or empty] x [a-z or empty]

#[derive(Debug, Error)]
pub enum DictError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid tjdict file: {0}")]
    InvalidFormat(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum SectionKind {
    StringBlob = 1,
    CharBuckets = 2,
    CharEntries = 3,
    PhraseLut = 4,
    PhraseKeys = 5,
    PhraseEntries = 6,
    JianpinLut = 7,
    JianpinKeys = 8,
    JianpinEntries = 9,
    EnglishLut = 10,
    EnglishEntries = 11,
    SymbolEntries = 12,
}

impl SectionKind {
    pub fn from_u32(v: u32) -> Option<Self> {
        match v {
            1 => Some(Self::StringBlob),
            2 => Some(Self::CharBuckets),
            3 => Some(Self::CharEntries),
            4 => Some(Self::PhraseLut),
            5 => Some(Self::PhraseKeys),
            6 => Some(Self::PhraseEntries),
            7 => Some(Self::JianpinLut),
            8 => Some(Self::JianpinKeys),
            9 => Some(Self::JianpinEntries),
            10 => Some(Self::EnglishLut),
            11 => Some(Self::EnglishEntries),
            12 => Some(Self::SymbolEntries),
            _ => None,
        }
    }
}

/// 将任意 ASCII 字节串的前 2 字节映射到 0..729 桶索引，用于 O(1) 缩小二分范围
#[inline]
pub fn prefix_lut_index(bytes: &[u8]) -> usize {
    let b0 = bytes
        .first()
        .copied()
        .map(|b| if b.is_ascii_lowercase() { (b - b'a' + 1) as usize } else { 0 })
        .unwrap_or(0);
    let b1 = bytes
        .get(1)
        .copied()
        .map(|b| if b.is_ascii_lowercase() { (b - b'a' + 1) as usize } else { 0 })
        .unwrap_or(0);
    b0 * 27 + b1
}

/// 标准 IEEE CRC32（纯 Rust 查表实现，零外部依赖）
pub fn crc32(data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for i in 0..256u32 {
            let mut c = i;
            for _ in 0..8 {
                c = if (c & 1) != 0 {
                    0xEDB88320u32 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
            t[i as usize] = c;
        }
        t
    });
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc = table[((crc ^ b as u32) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

// --- 二进制记录尺寸常量（小端编码，安全读写无未对齐 UB） ---
pub const CHAR_BUCKET_BYTES: usize = 8; // start: u32, count: u32
pub const CHAR_ENTRY_BYTES: usize = 12; // word_off: u32, word_len: u16, flags: u8, pad: u8, freq: u32
pub const LUT_RANGE_BYTES: usize = 8; // begin: u32, end: u32
pub const KEY_SPAN_BYTES: usize = 12; // key_off: u32, key_len: u16, entry_count: u16, entry_begin: u32
pub const PHRASE_ENTRY_BYTES: usize = 12; // word_off: u32, word_len: u16, flags: u8, syl_count: u8, freq: u32
pub const JIANPIN_ENTRY_BYTES: usize = 16; // word_off: u32, word_len: u16, pinyin_off: u32, pinyin_len: u16, freq: u32
pub const ENGLISH_ENTRY_BYTES: usize = 16; // lower_off: u32, lower_len: u16, display_off: u32, display_len: u16, freq: u32
pub const SYMBOL_ENTRY_BYTES: usize = 16; // trigger_off: u32, trigger_len: u16, sym_off: u32, sym_len: u16, freq: u32
