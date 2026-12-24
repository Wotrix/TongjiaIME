# 桐家输入法（Tongjia IME）系统架构地图

> 跨层不变量、SLA 红线与隐私约束见 [8 层流水线契约](docs/architecture/pipeline-contracts.md)；本地个性化重排见 [local-learning.md](docs/architecture/local-learning.md)；历史专题与微观实现备忘归档于 [design-notes.md](docs/architecture/design-notes.md)。

---

## 一、端到端 8 层流水线

```text
[L0] 宿主与前端层         tj-win-tsf / tj-ipc
       TSF 焦点与上文采集、隐私/密码框熔断、快速连打队列、OVERLAPPED 异步硬超时 IPC
           ↓
[L1] 会话与输入归一化层    tj-session / tj-core
       组合态编辑、全拼/双拼/五笔统一抽象、保留原始撇号与大小写意图、续词/重选/延迟转换
           ↓
[L2] 图解码与双通道召回层  tj-lattice / tj-decoder / tj-dict
       音节格 → 词图（精确/简拼/模糊音/受控错拼/英文混输/个人词）→ 增量 Viterbi + 长句 Two-Pass 恢复
           ↓
[L3] 正交候选证据池       tj-core::types (Candidate + PathEvidence)
       去重保优 + 显式拆解 lm / lex / structure / edit / personal / neural / rule 证据
           ↓
[L4] 正交基础排序层       tj-ranker (exact / order)
       精确原拼锚定、单错/长句伪精确软竞争准入、首屏错拼名额控制（同源信号禁复算）
           ↓
[L5] 按需神经语义精排层    tj-lm (neural / gram / nnlm) + tj-filter::neural
       同步 8×448 共享前缀树精排（含长句伪精确终审、半拼扩池、有上文净增益护栏）+ 6×256 上下文简拼主通道
           ↓
[L6] 编排与用户主权层      tj-filter (composer / quality / compact / slots / modes)
       屏蔽绝对不可见、置顶必落指定槽、质量分类器与紧凑页长、V/U/格式/符号/日期直出
           ↓
[L7] 服务渲染与系统集成    tj-win-svc / tj-settings
       无闪烁 GDI 候选窗、游戏自绘、工具栏、剪贴板、离线语音、应用级中英记忆、在线更新与备份
           ↓
[L8] 学习飞轮与门禁守门    tj-userdb / tj-reranker / tj-eval
       正负反馈衰减学习、场景隔离 + scripts/verify_gates.ps1 10 大发版零退步门禁
```

---

## 二、Workspace Crate 职责与边界

| Crate | 核心职责 | 关键约束 / 接缝 |
| :--- | :--- | :--- |
| `tj-core` | 共享领域类型（`Candidate`、`PathEvidence`、`EngineConfig`、音节表、双拼、键盘距离） | 零重依赖；全部排序分数分量必须经 `PathEvidence` 显式归因 |
| `tj-dict` / `tj-dict-compiler` | 零拷贝 mmap 词典（全拼、单字、简拼、英文、符号索引）与离线编译器 | 只读热路径，O(1) 游标查询 |
| `tj-lattice` | 原始按键归一化、撇号/大写软边界识别、拼音音节格构建 | 保留原始键位供纠错与分段上屏映射 |
| `tj-lm` | 静态 8-gram（`gram.rs`）、同步 `8×448` / `6×256` 共享前缀树推理（`neural.rs`）、长上下文 NNLM（`nnlm.rs`） | 内置 25ms 慢推理熔断与 300s 空闲内存回收 |
| `tj-decoder` | 词图构边、增量 Viterbi 搜索、英文/术语识别、长句 1-Edit 局部恢复、流式分页器 | 增量缓存与冷解码前 12 项 100% 严格等价 |
| `tj-ranker` | 精确锚点护栏（`exact.rs`）、基础排序与首屏配额（`order.rs`） | 仅消费已有证据，绝不二次累加静态 LM/词频 |
| `tj-filter` | 候选编排总入口（`composer.rs`）、神经精排（`neural.rs`）、质量裁决与紧凑页长、特殊模式与用户主权 | 置顶与屏蔽主权最高，推迟优于误删 |
| `tj-session` | 会话状态机、续词联想、上屏重选、免切换延迟转换、五笔与局部选词续拼 | 统一屏蔽不同方案差异 |
| `tj-userdb` / `tj-reranker` | 个人词库/搭配/屏蔽/置顶/时间衰减与可选本地个性化重排 | 写盘不阻塞按键热路径，隐私框绝对跳过 |
| `tj-ipc` | 命名管道协议与异步编解码 | 前后端唯一通信契约 |
| `tj-win-tsf` | Windows TSF 进程内前端（编辑会话、焦点/隐私感知、快打队列、热键接管） | **不依赖 `tj-core`**；硬超时保护永不阻塞宿主 UI |
| `tj-win-svc` / `tj-settings` | 后台常驻服务（候选窗渲染、托盘、剪贴板、语音、备份）与 WebView2 设置中心 | 热部署路径位于 `dist\`，由 `scripts/hot_deploy.ps1` 管理 |
| `tj-eval` | 离线归因追踪（`--trace`）、6 大发版门禁与配对探针（`rank_probe`） | 由 `scripts/verify_gates.ps1` 统一编排验收 |

---

## 三、常用工程命令

- **一键全量验收（10 大门禁 + 6 核心 crate 单测）**：`.\scripts\verify_gates.ps1`
- **单条排序全链路归因**：`.\target\release\tj-eval.exe --trace <pinyin> "<context>"`
- **本机热部署并核验 SHA256 与 PID**：`.\scripts\hot_deploy.ps1`（改了 TSF/IPC/设置加 `-All`）
- **独立构建与发布打包**：见 [DEVELOPMENT.md](DEVELOPMENT.md)
