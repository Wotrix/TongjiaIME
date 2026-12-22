use windows_core::GUID;

/// 桐家输入法 (Rust) 全新独立 CLSID —— 与旧版 C++ TSF 完全隔离，可并行共存随时切换
pub const CLSID_TONGJIA_RUST_TIP: GUID = GUID::from_u128(0x8a74c3e1_9b52_4f8a_a1d6_3e92c7b41058);

/// 桐家输入法 (Rust) 简体中文语言配置 Profile GUID
pub const GUID_TONGJIA_RUST_PROFILE: GUID = GUID::from_u128(0xb2e91d40_6c83_4a27_9f15_7d48e2a63c91);

/// 预编辑输入态显示属性 GUID（Win11 记事本 / Word / Edge 原生虚线下划线）
pub const GUID_TONGJIA_DISPLAY_ATTR_INPUT: GUID =
    GUID::from_u128(0x4f91a2c3_7b28_4d6e_9a41_5c8e3f21b709);

/// TSF UI-less 候选列表元素 GUID（供独占全屏 / DirectX 游戏自绘候选框）
pub const GUID_TONGJIA_CANDIDATE_UI_ELEMENT: GUID =
    GUID::from_u128(0x6c28e4b7_1a53_4f9c_8b72_9d41e6c5a304);

/// 微软文档定义但部分 SDK 未导出的 GUID_TFCAT_TIPCAP_IME
pub const GUID_TFCAT_TIPCAP_IME: GUID = GUID::from_u128(0x49d2f9cf_1f5e_11d7_a6d3_00065b84435c);

/// 简体中文 LANGID (zh-CN)
pub const LANGID_ZH_CN: u16 = 0x0804;

pub const SERVICE_DESC: &str = "桐家输入法 Text Service";
pub const PROFILE_NAME: &str = "桐家输入法";
