# 桐家输入法（Tongjia IME）Agent 工程指南

本仓库是 Windows 11 原生 Rust + TSF 拼音/双拼/五笔输入法工作区。改动核心逻辑前，先对齐以下硬约束与按需指针。

## 一、核心原则（唯一事实源）

1. **禁止打补丁，坚持结构机制**：所有解码、纠错、简拼与排序改进必须基于语言学规律、词图/概率模型与统一结构接口；禁止硬编码特定词条或句子白名单。
2. **零退步与证据交付**：核心引擎改动后必须经 `scripts/verify_gates.ps1` 全量复核；汇报严格区分「已实测通过」与「未验证」。
3. **深模块与单事实源**：遵循 `codebase-design` 词汇（Module / Interface / Seam / Depth / Locality）；候选合法性、精确锚定与神经终审阈值保持单一事实源，不在多处复制近似条件。

## 二、绝对红线与环境约定

- **构建与测试**：在仓库根目录执行，统一加 `--locked --offline`；涉及真实词典/模型测试前设置：
  - `$env:TJ_DATA_DIR = (Resolve-Path data).Path`
  - `$env:ORT_DYLIB_PATH = (Resolve-Path data/neural/onnxruntime.dll).Path`
- **禁止破坏既有资产**：严禁删除 `data/` 下的模型与词典（`lm_step.ort`、`tongjia.tjdict`、`wanxiang-lts-zh-hans.gram`、`tons/`）及 `dist/` 下历史 `.backup-*` / `.old.*` 文件。
- **跨 crate 边界**：`tj-win-tsf` 不依赖 `tj-core`（TSF 热路径极简零重依赖，汉字范围用 `('\u{4E00}'..='\u{9FFF}').contains(&c)`）；热路径 IPC 严禁同步阻塞。
- **已验证排序禁区**（详见 `tj-ranking-diagnose` Skill）：
  - 上下文简拼保持 `6×256` 主通道 + `8×448` 精准救援共识，禁止用 `8×448` 单独取代 `6×256` 扫全简拼池；
  - 5+ 字纠错长句严禁叠加 `lm_damp > 0`（防止高频日常词反杀专业搭配如「网络连接超时了」）；
  - 长句局部恢复必须经 `8×448` 高置信语义终审（防止误纠正常新词/表达如「打开豆包问一下」「男神标准不是伟大高吗」「希望明天的天气能晴朗一些」）。

## 三、按需上下文指针（Context Pointers）

- **架构地图与模块职责**：调整跨 crate 依赖、拆分模块或理解端到端流程时，读 [ARCHITECTURE.md](ARCHITECTURE.md)。
- **8 层流水线契约与 SLA 红线**：修改解码、排序、神经重排、置顶/屏蔽或隐私熔断不变量时，读 [docs/architecture/pipeline-contracts.md](docs/architecture/pipeline-contracts.md)。
- **历史微观设计与边界备注**：排查特定历史特性（安装器、备份迁移、成对符号、延迟转换细节）时，读 [docs/architecture/design-notes.md](docs/architecture/design-notes.md)。
- **排序问题归因与无补丁优化**：调优候选排序、纠错、简拼、半拼或排查误排时，激活 `.agents/skills/tj-ranking-diagnose/SKILL.md`。
- **发版全量门禁验收**：引擎或过滤器改动完成、准备验收零退步时，激活 `.agents/skills/tj-verify-gates/SKILL.md`（执行 `scripts/verify_gates.ps1`）。
- **本机热部署**：验收全绿后更新本机运行中的输入法时，激活 `.agents/skills/tj-hot-deploy/SKILL.md`（执行 `scripts/hot_deploy.ps1`）。
