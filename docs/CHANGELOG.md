# Changelog

## v0.1.0 — 2026-07-24

### NianIME（念输入法）正式主线发布

- **NianIME 独立主线建立** — 从 Task1 迁移重构中正式命名为 `nian-ime`，独立 git 仓库，`main` 分支即主线
- **CandidatePipeline** — 完整候选生成管线：NianAnalyzer → CandidateGenerator → CandidatePool → DecoderAdapter → CandidateRanker
- **Decoder (DAG / Viterbi)** — 基于 DAG + Viterbi 的拼音解码器，支持 Top-K 路径搜索
- **Lexicon 词库模块** — Trie 索引 + 文本 Loader，支持 2M+ 词条
- **NianAnalyzer v1** — 输入分析层：音节切分、模糊展开、输入规范化
- **UserDictionary** — 用户词库，支持词频学习和文本持久化
- **Voice 模块迁移** — 移除旧 `ICandidateRanker` 依赖，适配新架构
- **CLI Demo** — `tools/demo/nian_demo`：全链路交互式演示
- **152 tests passed** — 完整单元测试覆盖，零失败

### 技术栈

- C++17 + STL，零平台依赖
- MSVC 构建，Ninja 生成器
- C ABI 对外接口 (`extern "C"`)

### 已知限制

- 当前嵌入词典仅包含 217 条测试数据
- 平台适配层（TSF / macOS / Android）尚未实现
- AI 和语音模块就绪但未激活