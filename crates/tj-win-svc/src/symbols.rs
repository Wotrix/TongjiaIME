//! 共享符号/Emoji/颜文字面板数据已下沉至跨平台内核 `tj_core::symbols`（Windows / Android / iOS 三端复用）。
pub use tj_core::symbols::{current_category, SYMBOL_CATEGORIES};
