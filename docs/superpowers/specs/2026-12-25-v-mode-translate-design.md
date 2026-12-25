# `v` 键快捷菜单升级与「边打边译」设计规格书

**日期**：2026-12-25  
**适用工程**：`tongjia/`（桐家输入法 Windows 11 原生 Rust + TSF 工作区）  
**状态**：待评审  

---

## 一、背景与目标

桐家输入法现有单按 `v` 键弹出的工具菜单（`PopupView::ToolsMenu`）为 3×2 共 6 项（计算 / 剪贴板 / 常用语 / 简繁切换 / 符号 / 设置），尚未提供面向日常聊天的「边打边译」和一键「语音输入」入口。

本次变更的目标：
1. **重构 `v` 键快捷菜单**：移除「简繁切换」（托盘与快捷键仍保留），新增「翻译」与「语音输入」，按高频优先重排为 **7 项对称布局（3×2 输入工具网格 + 底部通栏「设置」）**。
2. **新增输入法内「边打边译」模式**：选中「翻译」后在候选窗内实时打中文或英文并即时呈现译文，回车/空格/点击一键上屏译文，支持连续翻译与随时 `Esc` 退出。
3. **遵循「复用优先、最低复杂度、双阶段演进」原则**：
   - **Phase 1（本期实现）**：复用项目内现有 [engloss.rs](../../../crates/tj-filter/src/engloss.rs)（本地 mmap ECDICT 词典）作为微秒级离线词典快路径，并复用 [llm.rs](../../../crates/tj-win-svc/src/voice/llm.rs) + [cloud.rs](../../../crates/tj-win-svc/src/voice/cloud.rs)（Windows 原生 WinHTTP + DPAPI 加密存 Key，支持 DeepSeek / 百炼 / 豆包 / SiliconFlow / OpenAI / **本地 Ollama**）作为整句多语种翻译主路径，零新增第三方 crate 依赖。
   - **Phase 2（接口预留）**：在统一 `TranslateProvider` 抽象中预留 `OfflineNmtProvider` 扩展点，后续接入基于现有 `ort` 运行时与 `updates/models.json` 分包体系的本地离线 ONNX 模型（如 Helsinki-NLP OPUS-MT INT8，CC-BY-4.0）时，无需改动状态机与 UI。
4. **守住系统边界与隐私红线**：
   - 零改动 `tj-win-tsf`、`tj-ipc` 与核心拼音解码/排序管线；
   - 默认零云端上报，仅在用户主动配置 AI 接口并进入翻译模式后发请求；
   - 翻译模式内容绝不写入 `userdb`、个人学习日志或重排采样。

---

## 二、`v` 键工具菜单设计（`PopupView::ToolsMenu`）

### 2.1 7 项布局与排序

总项数 `TOOLS_MENU_COUNT = 7`，顶部为 3×2 输入工具网格，底部为全宽通栏「设置」（避免 2 列 7 项右下角留白缺角）：

| 索引 | 位置 | 标题 | 动作 |
| :--- | :--- | :--- | :--- |
| `0` | Row 0, Col 0 | `翻译` | 清空 `v` 组合串，进入 `PopupView::TranslateBar` 边打边译模式 |
| `1` | Row 0, Col 1 | `语音输入` | 清空 `v` 组合串并复位面板，调用 `VOICE_CTRL.toggle_dictation(core)` |
| `2` | Row 1, Col 0 | `剪贴板` | 刷新剪贴板、清空 `v`，打开独立「输入板」定位至 `clipboard` Tab |
| `3` | Row 1, Col 1 | `常用语` | 重载 `snippets.txt` 并切入 `PopupView::SnippetPicker` |
| `4` | Row 2, Col 0 | `符号` | 清空 `v`，打开独立「输入板」定位至 `symbols` Tab |
| `5` | Row 2, Col 1 | `计算` | 退出菜单并保留 `v` 组合串，切入 V 模式计算/金额大写/日期/单位换算 |
| `6` | Row 3（通栏） | `设置` | 清空 `v` 并打开独立设置中心 |

> **排序依据**：直接敲 `v12*3`、`v2026.12.6`、`v37.5c` 本身已支持自动退出菜单直通 V 模式计算，因此将需要点选进入的「翻译」置为默认首项（`v + 空格` 秒进翻译），「语音输入」置为第 2 项。

### 2.2 键盘与鼠标导航规则

- **初始选中**：单按 `v` 弹出菜单时 `tool_selected = 0`（高亮「翻译」）。
- **网格与通栏导航**：
  - `Left`：`0` 不动；`1..=6` 减 1（通栏 `6` 左移落至 `5`）。
  - `Right`：`0..=5` 加 1；`6` 不动。
  - `Down`：`0..=3` 加 2；`4` 或 `5` 下移均落至通栏 `6`（并记录 `tool_last_col = idx % 2` 以便上移回原列）；`6` 不动。
  - `Up`：`2..=5` 减 2；`6` 上移回到 `4 + tool_last_col`（默认 `4`）；`0..=1` 不动。
  - `Space` / `Enter`：执行 `run_tool_in_slot(slot, tool_selected)`。
  - 紧跟数字/运算符号（`0..=9`、`(`、`-`、`.`）：保持现有行为，立即退出菜单并无缝进入 V 模式计算。
  - `Backspace` / `Esc`：退出菜单并清除 `v` 组合串。
- **渲染规格**：
  - 窗口宽度维持 `384dp`，高度为 `41 * 4 + 1 = 165dp`（4 行等高行轨，前 3 行 2 列等宽胶囊，第 4 行单通栏胶囊并在右侧绘制细提示箭头 `›`）。
  - `draw_tool_icon` 按新索引绘制 7 个线框矢量图标：
    - `0` 翻译（双语 `译 / A` 简洁线框图标）
    - `1` 语音输入（复用工具栏麦克风线框风格）
    - `2` 剪贴板
    - `3` 常用语
    - `4` 符号
    - `5` 计算
    - `6` 设置（齿轮）

---

## 三、「边打边译」状态机与交互闭环

### 3.1 会话态数据结构

在 `SessionSlot` 中挂载轻量独立结构 `TranslateSessionState`（仅 `PopupView::TranslateBar` 激活时有效，退出即清空）：

```rust
pub(crate) struct TranslateSessionState {
    /// 已通过选词或直接英文输入累积的待译原文
    pub source_text: String,
    /// 当前目标语种代码（"auto" | "en" | "zh" | "ja" | "ko" | "fr" | "de" | "es" | "ru" | "zh-tw"）
    pub target_lang: String,
    /// 最近一次就绪的译文
    pub translated: String,
    /// 译文对应的原文快照（用于判断当前译文是否仍与输入同步）
    pub translated_for: String,
    /// 实际翻译方向短标签（如 "英" / "中" / "日"）
    pub resolved_lang_label: String,
    /// 当前翻译状态
    pub status: TranslateStatus,
    /// 单调递增请求序号，用于丢弃过期异步回调
    pub seq: u64,
    /// 用户在翻译进行中按下回车，待本次回调到达后自动上屏译文
    pub commit_on_ready: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub(crate) enum TranslateStatus {
    #[default]
    Idle,
    Translating,
    Ready,
    NeedConfig,
    Error(String),
}
```

- **默认语种**：进入翻译模式时，优先沿用上次在翻译条内选择的语种；首次进入时读取 `prefs.voice_translate_target`（若为空或 `"en"` 则默认 `"auto"`，实现中文自动译英、英文自动译中）。
- **循环语种列表**：`["auto", "en", "zh", "ja", "ko", "fr", "de", "es", "ru", "zh-tw"]`，界面胶囊显示：`自动 ▾`（有原文后自动标示如 `中 → 英 ▾` / `英 → 中 ▾`）或指定目标语（如 `→ 日语 ▾`）。

### 3.2 实时预览原文合成规则

定义单一纯函数 `effective_translate_source(slot) -> String`：
- 若 `slot.session.is_composing()` 为真（用户正在敲拼音/英文组合串）：
  - 取当前高亮候选（`candidates.get(selected_index)`，若无则回落 `raw_active_input`），与 `source_text` 拼接（两者若均为 ASCII 字母/数字边界则中间补单空格，否则直接拼接）。
- 若 `slot.session.is_composing()` 为假：
  - 直接返回 `source_text`。

每次 `effective_translate_source` 或 `target_lang` 发生变化时，递增 `seq` 并提交翻译请求。

### 3.3 完整按键行为表

当 `slot.view == PopupView::TranslateBar` 时：

| 按键 | 场景 A：正在敲拼音（`slot.session.is_composing() == true`） | 场景 B：无未选拼音（`slot.session.is_composing() == false`） |
| :--- | :--- | :--- |
| 字母 / 标点 | 交由 `slot.session.handle_char` 正常组词；若返回 `Commit(text)`（如中文标点或顶字上屏），截获该文本追加到 `source_text`，**不直接提交给宿主应用**，保持 `TranslateBar` 激活并触发翻译 | 若为 ASCII 字母且 `chinese_mode == false` 或 Shift 大写/数字/标点：直接追加到 `source_text` 并触发翻译；若为中文模式下小写字母：交给 `slot.session.handle_char` 开启拼音组词（截获其 `Commit` 同左） |
| `1..=9` | 选中对应拼音候选词 → 追加到 `source_text` 并触发翻译 | 追加数字字符到 `source_text` 并触发翻译 |
| `Space` | 选中当前高亮拼音候选词 → 追加到 `source_text` 并触发翻译 | 若 `source_text` 为空：退出翻译模式并放行；若 `source_text` 为纯 ASCII 英文：追加空格 `' '` 继续输入英文句；若 `source_text` 含中文且译文非空：快捷上屏译文（同 `Enter`） |
| `Enter` | 先将当前高亮候选（或原串）并入 `source_text`；若译文已与最终原文同步则直接上屏译文，否则触发立即翻译（跳过防抖）并标记 `commit_on_ready = true` 收到译文后通过 `PendingAsyncSync::Commit` + `post_tsf_sync` 上屏（超时/失败不丢原文） | 若 `translated` 非空且已匹配当前 `source_text`：直接 `KeyOutcome::Commit(translated)` 上屏译文，随后清空 `source_text` 与 `translated`，**保持在 `TranslateBar` 模式**便于连续翻译；若译文仍在请求中：标记 `commit_on_ready = true` 并在回调到达时异步上屏；若 `source_text` 为空：退出翻译模式并放行 `Enter` |
| `Backspace` | 正常删除拼音串最后一个字母；刷新候选与预览翻译 | 若 `source_text` 非空：删除 `source_text` 最后一个字符（`pop()`）并重新触发翻译；若 `source_text` 已空：退出翻译模式（恢复 `PopupView::Compact`） |
| `Tab` | 切换目标语种（下一项）并立即触发重译 | 切换目标语种（下一项）并立即触发重译 |
| `Left` / `Right` / 翻页 | 正常在底部候选行内移动高亮候选或翻页 | 无操作（消费，不扰乱宿主光标） |
| `Esc` | 清空当前拼音组合串，保留已累积的 `source_text` | 退出翻译模式、取消在途翻译请求、恢复 `PopupView::Compact` |
| `FocusLost` / `DocumentFocus` | 立即退出翻译模式、取消在途请求、复位状态 | 同左 |

### 3.4 与 TSF 的零改动契约

- 当 `slot.view == PopupView::TranslateBar` 时：
  - `build_response`（统一在 `tj-win-svc` 封装辅助函数 `finalize_ipc_response`）将 `resp.is_composing = true`，且 `resp.preedit = String::new()`（不在宿主编辑框内残留中间中文原文或下划线）；
  - 当触发上屏译文（`OutcomeKind::Commit`）并保持连续翻译模式时：
    - `resp.commit_text = Some(translated)`、`resp.literal_commit = true`、`resp.is_composing = true`；
    - TSF 执行 `candidate_commit` 将译文干净落入宿主光标处，同时因 `st.is_composing` 仍为 `true`，后续敲键继续路由至 `tj-win-svc` 的 `TranslateBar`；
  - 当通过异步回调（`commit_on_ready`）或鼠标点击译文区上屏译文时：
    - 写入 `slot.pending_sync.push(PendingAsyncSync::Commit(translated))` 并调用 `post_tsf_sync(slot.host_hwnd)`，复用既有 0.1ms 实时上屏链路（同时保证 `PollPendingCommit` 在 `slot.view == PopupView::TranslateBar` 时同样返回 `is_composing = true`）；
  - 当退出翻译模式时：`resp.is_composing = false`，TSF 自动清理组合态并交还键盘控制权。
- 隐私与学习隔离：在 `TranslateBar` 模式下，选词不调用 `mark_userdb_dirty`、不写入 `selection_log`、不触发 `schedule_slow_rerank`。

---

## 四、候选窗 UI 设计（`PopupView::TranslateBar`）

复用现有无闪烁双缓冲 GDI+ 候选窗（[popup_render.rs](../../../crates/tj-win-svc/src/popup_render.rs)），严格遵循全局规则 6（文案克制、不暴露底层模型名）：

### 4.1 三层紧致布局

- 宽度：动态自适应 `360dp ~ 520dp`（随原文/译文长度平滑扩展并钳制在屏幕安全区内）。
- **第 1 层 · 译文与语种栏（高度 40dp，多行译文自动扩展最多 3 行）**：
  - 左侧：可点击语种胶囊（如 `中 → 英 ▾`，命中目标 `HitTarget::TranslateSwitchLang`）；
  - 中部：译文正文（就绪时品牌主文色，可点击命中 `HitTarget::TranslateCommit` 直接上屏；翻译中显示轻灰 `…`；未配置 AI 且离线词典未命中时显示 `去设置配置 AI 接口 ›`，点击命中 `HitTarget::TranslateOpenSettings` 调用 `open_settings_window_tab(core, Some("voice"))` 直达设置页语音与 AI 配置区；出错时显示简短错误原因）；
  - 右侧：极简关闭 `×` 图标按钮（命中 `HitTarget::TranslateClose`）。
- **第 2 层 · 原文输入栏（高度 32dp，细分割线隔开）**：
  - 左侧显示已确认的 `source_text`；
  - 紧随显示当前正在敲的 `preedit_display`（带主题色底纹或细光标竖线，复用 `draw_pinyin_header_row` 视觉语言）；
  - 原文与拼音均为空时显示极简浅灰占位符 `输入文字实时翻译`。
- **第 3 层 · 紧凑拼音候选栏（按需展开，高度 38dp）**：
  - 仅在 `slot.session.is_composing()` 且存在候选时显示；
  - 直接复用现有紧凑单行候选绘制与命中逻辑（点击候选词同样进入 `source_text` 而不是直接上屏中文）。

---

## 五、翻译引擎与双阶段架构（`crates/tj-win-svc/src/translate.rs`）

### 5.1 统一 Provider 抽象与调度器

新增独立深模块 `crates/tj-win-svc/src/translate.rs`，将防抖、单飞取消、LRU 缓存与多引擎降级完全收口在单一模块内：

```rust
pub(crate) struct TranslateRequest {
    pub session_id: u64,
    pub seq: u64,
    pub text: String,
    pub target_lang: String,
    /// true 表示用户已按 Enter，跳过防抖立即请求
    pub immediate: bool,
}

pub(crate) struct TranslateResponse {
    pub session_id: u64,
    pub seq: u64,
    pub source_text: String,
    pub translated: Result<(String, String), TranslateError>, // (译文, 实际目标语短标签)
    pub is_offline_dict: bool,
}

pub(crate) enum TranslateError {
    NeedConfig,
    Failed(String),
}
```

### 5.2 三级执行链路（Phase 1 落地 L0 + L1，Phase 2 接入 L2）

1. **L0 本地词典同步快路径（微秒级，Phase 1）**：
   - 仅当目标语为 `auto` / `en` / `zh` 且输入为单个词或短语（无句末标点、不含多词长句）时尝试：
     - 若为纯英文词/短语：调用 `tj_filter::engloss::english_phrase` / `translate_en_to_zh`；
     - 若为 1~4 字纯中文词：调用 `tj_filter::engloss::translate_zh_to_en`；
   - 命中则**立即返回首帧译文**（无须等待防抖或网络）；若配置了 AI 接口且输入为短语/多义词，可选仅在未命中词典或长度超过单词阈值（如 > 4 汉字或含空格多词）时走 L1，保证单词查词极速且零 API 浪费。
2. **L1 AI 在线/本地 Ollama 整句路径（Phase 1）**：
   - 在 `voice/llm.rs` 新增 `pub fn inline_translate(cfg: &LlmConfig, text: &str, target_lang: &str) -> Result<(String, &'static str), String>`：
     - 复用 `call_chat_completion`（WinHTTP + DPAPI 加密存 Key，超时 10s，temperature `0.15`）；
     - `target_lang == "auto"` 时按 `is_mostly_chinese(text)` 自动双向切换 `en` / `zh`；
     - System Prompt 约束：仅输出可直接发送的自然译文，不带引号、不加解释、保持原文语气与末尾标点风格。
   - 后台单工作线程（`TranslateWorker`）使用 `Mutex + Condvar` 槽位合并：
     - 普通输入防抖 `280ms`；`immediate == true`（按回车）`0ms` 立即发请求；
     - 防抖窗口内新请求直接覆盖旧槽位；请求返回后由 `ServiceCore::apply_translate_result` 比对 `slot.translate.seq == resp.seq`，过期响应直接丢弃；
     - 内置 64 条内存 LRU 缓存（键为 `(target_lang, source_text)`），切语种往返或退格回原句零延迟命中。
3. **L2 离线 ONNX NMT 扩展桩（Phase 2 预留）**：
   - 在 `translate.rs` 内定义内部 trait `TranslateBackend`：
     - `LlmBackend`（Phase 1 已实现）
     - `OfflineNmtBackend`（Phase 2 占位结构体，`is_available()` 当前返回 `false`，注释清晰记录接入契约：基于现有 `ort` 运行时加载 `%LOCALAPPDATA%\Tongjia\models\translate-zh-en-v1` 下的 OPUS-MT INT8 encoder/decoder + SentencePiece 分词，单句超时保护 + 空闲 300s 卸载，模型来源 Helsinki-NLP CC-BY-4.0 登记于 `NOTICE.md`）。
   - 调度优先级：内存缓存 → L0 离线词典（单词/短语） → L1 已配置 AI 接口（支持本地 Ollama） → L2 已安装本地离线 NMT 模型 → 返回 `TranslateError::NeedConfig`。

---

## 六、错误处理与边界情况

1. **未配置 AI 接口**：单词/常见短语仍走 L0 离线词典可用；整句或非中英语种返回 `NeedConfig`，顶栏展示一行简洁引导并支持点击直达设置页 AI 配置。
2. **网络超时 / API 报错**：不崩溃、不丢失用户已输入的 `source_text`，顶栏展示简短错误提示（如「翻译超时」），用户可按 `Enter` 重试或按 `Esc` 退出。
3. **密码框 / 隐私框 / 游戏 UI-less 模式**：
   - 密码框由 TSF 熔断不进入 IME；
   - `FocusLost` 立即清空内存中的 `source_text` / `translated` 并丢弃在途回调；
   - 翻译模式内容绝不落盘到 `userdb.json`、`selection_log` 或诊断日志。
4. **双拼/五笔模式兼容**：按 `v` 呼出工具菜单的既有条件（全拼中文模式且 `enable_v_mode == true`）保持不变，避免与双拼/五笔码表冲突；进入 `TranslateBar` 后若当前会话切回普通输入，原有方案状态无损保留。

---

## 七、验证与验收计划

1. **单元测试（`cargo test -p tj-win-svc --locked --offline`）**：
   - `v` 键 7 项菜单索引映射、`Up/Down/Left/Right` 在 3×2 + 底部通栏间的完整导航边界测试；
   - `TranslateWorker` 防抖合并、过期 `seq` 丢弃、64 条 LRU 缓存命中、L0 离线词典中↔英单词快路径测试；
   - `TranslateBar` 端到端会话测试：按 `v` + `Space` 进入翻译 → 敲拼音选词进入 `source_text` → 模拟译文回调就绪 → `Enter` 上屏译文并保持连续翻译态 → `Tab` 切语种 → `Backspace` 删空退出 / `Esc` 退出 → `FocusLost` 清理验证；
   - 验证在翻译模式下 `userdb` 未被污染、不触发 `slow_rerank`。
2. **全量发版门禁（`.\scripts\verify_gates.ps1`）**：确认既有 10 大门禁与 6 核心 crate 单测零退步。
3. **本机实测（`.\scripts\hot_deploy.ps1`）**：在真实 Windows 编辑框验证 `v` 键 7 项菜单渲染、语音输入触发、边打边译拼音选词/上屏/切语种/退出手感与深浅主题视觉效果。
