use serde::{Deserialize, Serialize};
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int};
use std::sync::Arc;
use tj_core::{EngineConfig, FuzzyConfig, ShuangpinScheme};
use tj_dict::TjDict;
use tj_lm::{GramLm, NeuralReranker};
use tj_session::{InputSession, KeyOutcome};
use tj_userdb::UserDb;

pub struct TjEngineHandle {
    dict: Arc<TjDict>,
    lm: Arc<GramLm>,
    neural: Option<Arc<NeuralReranker>>,
    config: EngineConfig,
}

pub struct TjSessionHandle {
    session: InputSession,
}

#[derive(Serialize)]
struct FfiCandidate {
    text: String,
    comment: Option<String>,
    is_full: bool,
}

#[derive(Serialize)]
struct FfiSnapshot {
    preedit: String,
    confirmed_prefix: String,
    active_pinyin: String,
    cursor_pos: usize,
    highlighted: usize,
    chinese_mode: bool,
    chinese_punctuation: bool,
    candidates: Vec<FfiCandidate>,
}

#[derive(Serialize)]
struct FfiKeyResult {
    kind: &'static str, // "consumed" | "commit" | "passthrough"
    commit_text: Option<String>,
    snapshot: FfiSnapshot,
}

/// 打开共享只读 mmap 引擎资产（冷启动 <1ms，多会话共享同一份只读页）
#[no_mangle]
pub unsafe extern "C" fn tj_engine_open(
    dict_path_utf8: *const c_char,
    lm_path_utf8: *const c_char,
) -> *mut TjEngineHandle {
    if dict_path_utf8.is_null() || lm_path_utf8.is_null() {
        return std::ptr::null_mut();
    }
    let Ok(dict_str) = CStr::from_ptr(dict_path_utf8).to_str() else {
        return std::ptr::null_mut();
    };
    let Ok(lm_str) = CStr::from_ptr(lm_path_utf8).to_str() else {
        return std::ptr::null_mut();
    };
    let Ok(dict) = TjDict::open(dict_str, false) else {
        return std::ptr::null_mut();
    };
    let Ok(lm) = GramLm::open(lm_str) else {
        return std::ptr::null_mut();
    };
    // 跨平台可选自动加载同目录 `neural/` 下的离线重排模型（缺失自动降级为 None）
    let neural = std::path::Path::new(lm_str)
        .parent()
        .and_then(|dir| {
            NeuralReranker::try_open_from_data_dir(dir, NeuralReranker::recommended_threads())
        })
        .map(Arc::new);
    Box::into_raw(Box::new(TjEngineHandle {
        dict: Arc::new(dict),
        lm: Arc::new(lm),
        neural,
        config: EngineConfig::default(),
    }))
}

#[no_mangle]
pub unsafe extern "C" fn tj_engine_destroy(engine: *mut TjEngineHandle) {
    if !engine.is_null() {
        drop(Box::from_raw(engine));
    }
}

/// 创建输入会话（`userdb_path_utf8` 可传 NULL 使用纯内存模式）
#[no_mangle]
pub unsafe extern "C" fn tj_session_create(
    engine: *const TjEngineHandle,
    userdb_path_utf8: *const c_char,
) -> *mut TjSessionHandle {
    if engine.is_null() {
        return std::ptr::null_mut();
    }
    let eng = &*engine;
    let userdb = if userdb_path_utf8.is_null() {
        UserDb::in_memory()
    } else if let Ok(p) = CStr::from_ptr(userdb_path_utf8).to_str() {
        UserDb::open(p).unwrap_or_else(|_| UserDb::in_memory())
    } else {
        UserDb::in_memory()
    };
    let session = InputSession::new(
        Arc::clone(&eng.dict),
        Arc::clone(&eng.lm),
        userdb,
        eng.config.clone(),
    )
    .with_neural(eng.neural.clone());
    Box::into_raw(Box::new(TjSessionHandle { session }))
}

#[no_mangle]
pub unsafe extern "C" fn tj_session_destroy(handle: *mut TjSessionHandle) {
    if !handle.is_null() {
        let boxed = Box::from_raw(handle);
        let _ = boxed.session.userdb().save();
        drop(boxed);
    }
}

#[no_mangle]
pub unsafe extern "C" fn tj_session_handle_char_json(
    handle: *mut TjSessionHandle,
    ch: u32,
    shift_held: c_int,
) -> *mut c_char {
    if handle.is_null() {
        return std::ptr::null_mut();
    }
    let Some(c) = char::from_u32(ch) else {
        return std::ptr::null_mut();
    };
    let s = &mut (*handle).session;
    let outcome = s.handle_char(c, shift_held != 0);
    encode_outcome_json(s, outcome)
}

#[no_mangle]
pub unsafe extern "C" fn tj_session_handle_special_json(
    handle: *mut TjSessionHandle,
    action_code: c_int, // 1=Backspace, 2=Enter, 3=Escape, 4=Left, 5=Right, 6=ShiftTap, 7=TogglePunct
) -> *mut c_char {
    if handle.is_null() {
        return std::ptr::null_mut();
    }
    let s = &mut (*handle).session;
    let outcome = match action_code {
        1 => s.handle_backspace(),
        2 => s.handle_enter(),
        3 => s.handle_escape(),
        4 => s.handle_left(),
        5 => s.handle_right(),
        6 => s.handle_shift_tap(),
        7 => {
            s.toggle_punctuation_mode();
            KeyOutcome::Consumed
        }
        _ => KeyOutcome::PassThrough,
    };
    encode_outcome_json(s, outcome)
}

#[no_mangle]
pub unsafe extern "C" fn tj_session_select_json(
    handle: *mut TjSessionHandle,
    index: c_int,
) -> *mut c_char {
    if handle.is_null() || index < 0 {
        return std::ptr::null_mut();
    }
    let s = &mut (*handle).session;
    let outcome = s.select_candidate(index as usize);
    encode_outcome_json(s, outcome)
}

#[no_mangle]
pub unsafe extern "C" fn tj_string_free(ptr: *mut c_char) {
    if !ptr.is_null() {
        drop(CString::from_raw(ptr));
    }
}

/// 跨端增量配置热更新补丁（Windows / Android / iOS 统一 JSON 协议）
#[derive(Deserialize)]
struct FfiConfigPatch {
    shuangpin: Option<String>,
    traditional_mode: Option<bool>,
    auto_space_cjk_latin: Option<bool>,
    auto_pair_punctuation: Option<bool>,
    enable_en_gloss: Option<bool>,
    first_page_size: Option<usize>,
    fuzzy: Option<FuzzyConfig>,
}

/// 热更新会话配置（返回 0 成功，-1 失败）
#[no_mangle]
pub unsafe extern "C" fn tj_session_update_config_json(
    handle: *mut TjSessionHandle,
    config_json_utf8: *const c_char,
) -> c_int {
    if handle.is_null() || config_json_utf8.is_null() {
        return -1;
    }
    let Ok(json_str) = CStr::from_ptr(config_json_utf8).to_str() else {
        return -1;
    };
    let Ok(patch) = serde_json::from_str::<FfiConfigPatch>(json_str) else {
        return -1;
    };
    let s = &mut (*handle).session;
    if let Some(sp) = patch.shuangpin {
        s.config.shuangpin = ShuangpinScheme::from_key(&sp);
    }
    if let Some(t) = patch.traditional_mode {
        s.config.traditional_mode = t;
    }
    if let Some(a) = patch.auto_space_cjk_latin {
        s.config.auto_space_cjk_latin = a;
    }
    if let Some(p) = patch.auto_pair_punctuation {
        s.config.auto_pair_punctuation = p;
    }
    if let Some(g) = patch.enable_en_gloss {
        s.config.enable_en_gloss = g;
    }
    if let Some(ps) = patch.first_page_size {
        s.config.first_page_size = ps.clamp(3, 12);
    }
    if let Some(f) = patch.fuzzy {
        s.config.fuzzy = f;
    }
    0
}

/// 上屏后智能联想：返回 JSON 字符串数组 `["大家","老板",...]`（传 NULL 或空串自动基于最近上屏词）
#[no_mangle]
pub unsafe extern "C" fn tj_session_predict_next_json(
    handle: *const TjSessionHandle,
    prev_utf8: *const c_char,
    limit: c_int,
) -> *mut c_char {
    if handle.is_null() || limit <= 0 {
        return std::ptr::null_mut();
    }
    let prev = if prev_utf8.is_null() {
        ""
    } else {
        CStr::from_ptr(prev_utf8).to_str().unwrap_or("")
    };
    let preds = (*handle).session.predict_next_words(prev, limit as usize);
    serde_json::to_string(&preds)
        .ok()
        .and_then(|j| CString::new(j).ok())
        .map(CString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

/// 导入第三方词库（搜狗 `.scel` / Rime `.dict.yaml` / TXT），返回导入条数（失败返回 -1）
#[no_mangle]
pub unsafe extern "C" fn tj_session_import_dict(
    handle: *mut TjSessionHandle,
    path_utf8: *const c_char,
) -> c_int {
    if handle.is_null() || path_utf8.is_null() {
        return -1;
    }
    let Ok(p) = CStr::from_ptr(path_utf8).to_str() else {
        return -1;
    };
    match (*handle).session.userdb_mut().import_external_dict(p) {
        Ok(n) => n.min(c_int::MAX as usize) as c_int,
        Err(_) => -1,
    }
}

/// 导出个人词库 JSON 备份，返回词条数（失败返回 -1）
#[no_mangle]
pub unsafe extern "C" fn tj_session_export_backup(
    handle: *const TjSessionHandle,
    dest_utf8: *const c_char,
) -> c_int {
    if handle.is_null() || dest_utf8.is_null() {
        return -1;
    }
    let Ok(p) = CStr::from_ptr(dest_utf8).to_str() else {
        return -1;
    };
    match (*handle).session.userdb().export_backup(p) {
        Ok(n) => n.min(c_int::MAX as usize) as c_int,
        Err(_) => -1,
    }
}

/// 从 JSON 备份合并恢复个人词库，返回导入词条数（失败返回 -1）
#[no_mangle]
pub unsafe extern "C" fn tj_session_import_backup(
    handle: *mut TjSessionHandle,
    src_utf8: *const c_char,
) -> c_int {
    if handle.is_null() || src_utf8.is_null() {
        return -1;
    }
    let Ok(p) = CStr::from_ptr(src_utf8).to_str() else {
        return -1;
    };
    match (*handle).session.userdb_mut().import_backup(p) {
        Ok(n) => n.min(c_int::MAX as usize) as c_int,
        Err(_) => -1,
    }
}

/// 列出全部已屏蔽词 JSON：`[["pinyin","word"],...]`
#[no_mangle]
pub unsafe extern "C" fn tj_session_list_blocked_json(handle: *const TjSessionHandle) -> *mut c_char {
    if handle.is_null() {
        return std::ptr::null_mut();
    }
    let list = (*handle).session.userdb().list_blocked();
    serde_json::to_string(&list)
        .ok()
        .and_then(|j| CString::new(j).ok())
        .map(CString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

/// 恢复单条已屏蔽词（返回 1 已恢复，0 未找到，-1 参数无效）
#[no_mangle]
pub unsafe extern "C" fn tj_session_unblock(
    handle: *mut TjSessionHandle,
    pinyin_utf8: *const c_char,
    word_utf8: *const c_char,
) -> c_int {
    if handle.is_null() || pinyin_utf8.is_null() || word_utf8.is_null() {
        return -1;
    }
    let (Ok(py), Ok(w)) = (
        CStr::from_ptr(pinyin_utf8).to_str(),
        CStr::from_ptr(word_utf8).to_str(),
    ) else {
        return -1;
    };
    if (*handle).session.userdb_mut().unblock_word(py, w) {
        1
    } else {
        0
    }
}

/// 一键清空所有已屏蔽词，返回恢复条数（失败返回 -1）
#[no_mangle]
pub unsafe extern "C" fn tj_session_clear_blocked(handle: *mut TjSessionHandle) -> c_int {
    if handle.is_null() {
        return -1;
    }
    let n = (*handle).session.userdb_mut().clear_blocked();
    n.min(c_int::MAX as usize) as c_int
}

/// 导出跨平台共享的 8 分类 702 项符号/Emoji/颜文字面板 JSON（供 Android / iOS / 桌面直接渲染）
#[no_mangle]
pub extern "C" fn tj_symbols_catalog_json() -> *mut c_char {
    serde_json::to_string(tj_core::symbols::SYMBOL_CATEGORIES)
        .ok()
        .and_then(|j| CString::new(j).ok())
        .map(CString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

/// 导出 6 大按需勾选垂直分类词库目录 JSON：`[["programming","编程与软件开发"],...]`
#[no_mangle]
pub extern "C" fn tj_cell_dicts_catalog_json() -> *mut c_char {
    serde_json::to_string(tj_core::CELL_DICT_CATALOG)
        .ok()
        .and_then(|j| CString::new(j).ok())
        .map(CString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

/// 动态热挂载/热卸载分类词库（`ids_json_utf8` 为 JSON 字符串数组如 `["programming","ai_ml"]`），返回挂载总词条数
#[no_mangle]
pub unsafe extern "C" fn tj_session_set_cell_dicts_json(
    handle: *mut TjSessionHandle,
    cell_dir_utf8: *const c_char,
    ids_json_utf8: *const c_char,
) -> c_int {
    if handle.is_null() || cell_dir_utf8.is_null() || ids_json_utf8.is_null() {
        return -1;
    }
    let (Ok(dir), Ok(ids_str)) = (
        CStr::from_ptr(cell_dir_utf8).to_str(),
        CStr::from_ptr(ids_json_utf8).to_str(),
    ) else {
        return -1;
    };
    let Ok(ids) = serde_json::from_str::<Vec<String>>(ids_str) else {
        return -1;
    };
    let n = (*handle)
        .session
        .userdb_mut()
        .set_enabled_cell_dicts(dir, &ids);
    n.min(c_int::MAX as usize) as c_int
}

/// 显式指定扩展数据目录（含 `umode_radicals.tsv` 与 `en_gloss.tsv`），供 Android / iOS 初始化时调用
#[no_mangle]
pub unsafe extern "C" fn tj_set_filter_data_dir(data_dir_utf8: *const c_char) -> c_int {
    if data_dir_utf8.is_null() {
        return -1;
    }
    let Ok(dir) = CStr::from_ptr(data_dir_utf8).to_str() else {
        return -1;
    };
    tj_filter::umode::set_data_dir(dir);
    tj_filter::engloss::set_data_dir(dir);
    0
}

fn encode_outcome_json(s: &InputSession, outcome: KeyOutcome) -> *mut c_char {
    let snap = s.snapshot();
    let clean_len = snap.raw_active_input.bytes().filter(|&b| b != b'\'').count();
    let ffi_snap = FfiSnapshot {
        preedit: snap.preedit_display,
        confirmed_prefix: snap.confirmed_prefix,
        active_pinyin: snap.active_pinyin_display,
        cursor_pos: snap.cursor_pos,
        highlighted: snap.highlighted,
        chinese_mode: snap.chinese_mode,
        chinese_punctuation: snap.chinese_punctuation,
        candidates: snap
            .candidates
            .into_iter()
            .take(36)
            .map(|c| {
                let is_full = c.is_full_coverage(clean_len);
                FfiCandidate {
                    text: c.text,
                    comment: c.comment,
                    is_full,
                }
            })
            .collect(),
    };
    let (kind, commit_text) = match outcome {
        KeyOutcome::Consumed => ("consumed", None),
        KeyOutcome::Commit(t) => ("commit", Some(t)),
        KeyOutcome::PassThrough => ("passthrough", None),
    };
    let payload = FfiKeyResult {
        kind,
        commit_text,
        snapshot: ffi_snap,
    };
    match serde_json::to_string(&payload) {
        Ok(json) => CString::new(json).map(CString::into_raw).unwrap_or(std::ptr::null_mut()),
        Err(_) => std::ptr::null_mut(),
    }
}
