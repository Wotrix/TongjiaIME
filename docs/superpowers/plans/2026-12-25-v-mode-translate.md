# `v` 键快捷菜单升级与「边打边译」实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 将 `v` 键快捷菜单升级为 7 项对称布局（新增「翻译」「语音输入」，移除「简繁切换」），并落地输入法内「边打边译」模式（Phase 1：L0 本地词典快路径 + L1 复用现有 AI 接口；Phase 2：预留离线 ONNX NMT 扩展接口）。

**Architecture:** 全部改动收敛在 `crates/tj-win-svc` 内，零改动 `tj-win-tsf`、`tj-ipc` 及核心解码/排序管线。通过独立模块 `translate.rs` 封装防抖调度、单飞序号保护、64 条内存 LRU 缓存、L0 离线词典快路径、L1 `LlmBackend` 与 L2 `OfflineNmtBackend` 扩展桩；在 `main.rs` 扩展 `PopupView::TranslateBar` 状态机并将 `resp.is_composing = true` 透明衔接 TSF；在 `popup_render.rs` 重绘 7 项菜单（3×2 + 底部通栏）与三层无闪烁 GDI+ 翻译条。

**Tech Stack:** Rust 2021、`tj-win-svc`、GDI+ / Win32、Windows 原生 WinHTTP + DPAPI（复用 `voice::cloud` / `voice::llm`）、本地 mmap ECDICT（复用 `tj_filter::engloss`）。

## Global Constraints

- 构建与测试统一在 `tongjia/` 根目录加 `--locked --offline`，涉及真实词典前设置 `TJ_DATA_DIR` 与 `ORT_DYLIB_PATH`。
- 零新增第三方 crate 依赖；严禁修改 `tj-win-tsf`、`tj-ipc` 或触碰核心排序热路径。
- 严格遵守隐私红线：翻译模式下内容不写入 `userdb`、`selection_log` 或诊断日志；`FocusLost` 立即退出并清空内存缓存的待译文本。
- UI 保持极简克制，不暴露底层模型名或开源方案来源，不堆冗余说明文字。

---

### Task 1: 在 `voice/llm.rs` 新增行内翻译接口与语种解析

**Files:**
- Modify: `crates/tj-win-svc/src/voice/llm.rs`

**Interfaces:**
- Produces:
  - `pub fn resolve_inline_target_code<'a>(text: &str, preferred_target: &'a str) -> &'a str`
  - `pub fn short_lang_label(code: &str) -> &'static str`
  - `pub fn inline_translate(cfg: &LlmConfig, text: &str, preferred_target: &str) -> Result<(String, &'static str), String>`

- [ ] **Step 1:** 在 `voice/llm.rs` 中新增 `resolve_inline_target_code`、`short_lang_label` 与 `inline_translate`，复用 `call_chat_completion` 与 `is_mostly_chinese`。
- [ ] **Step 2:** 在 `voice/llm.rs` 的 `#[cfg(test)]` 模块补充中/英自动双向目标语解析与短标签单元测试。

### Task 2: 新建 `crates/tj-win-svc/src/translate.rs` 深模块

**Files:**
- Create: `crates/tj-win-svc/src/translate.rs`

**Interfaces:**
- Consumes: `crate::voice::llm::{LlmConfig, inline_translate, is_mostly_chinese, resolve_inline_target_code, short_lang_label}`、`tj_filter::engloss`、`tj_dict::TjDict`
- Produces:
  - `TranslateStatus`、`TranslateSessionState`、`TranslateRequest`、`TranslateResponse`、`TranslateError`
  - `TranslateBackend` trait、`LlmBackend`、`OfflineNmtBackend`（Phase 2 扩展桩）
  - `TranslateWorker`（防抖、单飞覆盖、64 条 LRU 缓存、可注入 mock backend）
  - `try_offline_dict_translate`、`next_target_lang`、`lang_pill_text`、`default_target_lang`

- [ ] **Step 1:** 实现 `TranslateSessionState`、`TranslateBackend`、`LlmBackend`、`OfflineNmtBackend`、L0 离线词典快路径与 `TranslateWorker` 单后台防抖线程。
- [ ] **Step 2:** 编写 `translate.rs` 单元测试（防抖合并、立即请求、LRU 缓存、NeedConfig / Error 回传、语种循环、L0 词典中↔英单词快路径）。

### Task 3: 重构 `v` 键 7 项菜单与 `PopupView::TranslateBar` 状态机

**Files:**
- Modify: `crates/tj-win-svc/src/main.rs`

**Interfaces:**
- Consumes: `crate::translate::*`、`VOICE_CTRL`、`settings_ui::open_settings_window_tab`
- Produces:
  - `TOOLS_MENU_COUNT = 7` 与 7 项映射（0 翻译 / 1 语音输入 / 2 剪贴板 / 3 常用语 / 4 符号 / 5 计算 / 6 设置）
  - `PopupView::TranslateBar`、`HitTarget::{TranslateSwitchLang, TranslateCommit, TranslateOpenSettings, TranslateClose}`
  - `ServiceCore::apply_translate_result`、`schedule_translate_for_slot`、`finalize_ipc_response`

- [ ] **Step 1:** 更新 `TOOLS_MENU_COUNT = 7`、`SessionSlot`（加 `tool_last_col` 与 `translate: TranslateSessionState`）、`UiDisplayState`（加 `translate` 快照字段）及 `ServiceCore`（挂载 `translate_worker: OnceLock<TranslateWorker>` 并保存最近一次所选语种）。
- [ ] **Step 2:** 更新 `run_tool_in_slot`、`HitTarget::ToolItem` 及 `ToolsMenu` 上下左右导航逻辑（含第 3 行与通栏设置间的列记忆）。
- [ ] **Step 3:** 实现 `TranslateBar` 全量按键处理（字母/拼音选词截获、数字、Space、Enter 同步与 `commit_on_ready` 异步上屏、Backspace、Tab 切语种、Esc / FocusLost 退出）、鼠标点击响应及 `finalize_ipc_response`（保证 `is_composing = true`、`preedit = ""` 且不污染 `userdb` 与 `slow_rerank`）。

### Task 4: 重绘 7 项菜单与 `PopupView::TranslateBar` 候选窗

**Files:**
- Modify: `crates/tj-win-svc/src/popup_render.rs`

**Interfaces:**
- Consumes: `UiDisplayState::translate`、`PopupView::TranslateBar`、`HitTarget::Translate*`、`translate::lang_pill_text`

- [ ] **Step 1:** 更新 `draw_tool_icon` 支持 7 项新图标（0 翻译双语图标、1 麦克风、2 剪贴板、3 常用语、4 符号、5 计算、6 设置齿轮）。
- [ ] **Step 2:** 更新 `PopupView::ToolsMenu` 窗口尺寸（`384 × (41*4 + 1)`）与渲染逻辑（3×2 网格 + 第 4 行全宽通栏「设置」+ 右侧细箭头 `›`）。
- [ ] **Step 3:** 实现 `PopupView::TranslateBar` 尺寸测算与三层无闪烁 GDI+ 绘制（顶栏语种胶囊+译文/加载/引导/关闭按钮、中栏原文+拼音光标、按需底栏紧凑候选行）。

### Task 5: 端到端单元测试与全量门禁验证

**Files:**
- Modify: `crates/tj-win-svc/src/session_tests.rs`

- [ ] **Step 1:** 在 `session_tests.rs` 补充 7 项菜单导航/触发测试、`TranslateBar` 端到端打字→选词→异步回调→回车连续上屏→`Tab` 切语种→`Backspace`/`Esc`/`FocusLost` 退出及零词库污染测试。
- [ ] **Step 2:** 运行 `cargo test -p tj-win-svc --locked --offline` 验证全部新增与既有测试通过。
- [ ] **Step 3:** 运行 `.\scripts\verify_gates.ps1` 验证全量 10 大门禁与核心 crate 单测零退步。
