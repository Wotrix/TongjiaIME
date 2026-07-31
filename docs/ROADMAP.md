# Roadmap

## v0.1 — 核心引擎 ✅

| 模块 | 状态 |
|------|------|
| CandidatePipeline | ✅ 完成 |
| Decoder (DAG / Viterbi) | ✅ 完成 |
| NianAnalyzer v1 | ✅ 完成 |
| Lexicon | ✅ 完成 |
| UserDictionary（词频、时间戳、Storage 抽象） | ✅ 完成 |
| C ABI | ✅ 完成 |
| CLI Demo | ✅ 完成 |
| 当前验证基线：Windows x64 `nian_tests.exe`（Total: 200）、CTest 2/2、Python 74/25 | ✅ 已记录 |

## v0.2 — 词典引擎 ✅

- 大规模真实词库接入（2M+ entries；`data/dictionary/runtime/core.ndict` 作为本地/Release 制品分发，不提交 Git）
- NLF v1 离线构建管线
- mmap 词库加载
- DAT Trie（双数组 Trie）索引
- 词库热更新

## v0.3 — 语言模型 ✅

- Unigram / Bigram / Trigram 语言模型
- N-gram 概率计算
- 候选评分优化
- 上下文感知排序

## v0.4 — Platform

- Windows TSF 适配层
- macOS 适配层
- Android 适配层
- iOS 适配层
- Android SQLite/JNI 用户词典 Storage
- iOS SQLite / Core Data / App Group 用户词典 Storage

## v0.5 — AI & Voice

- AI 整句补全
- AI 智能预测
- 语音识别集成
- 多模态输入

## Future

- 云同步词库
- 个性化学习模型
- 跨设备输入体验
最新版本 **v0.2.4（2026-07-31）** 已发布并标记在 main；Release 仅含源码，运行时词库与语言模型继续通过本地／制品渠道分发。

> 验证说明（2026-07-31）：完整 `nian_tests` 目标已恢复，测试列表只登记实际存在的源文件，fixture 已同步当前资源与 `.ndict` 结构。在 Windows x64 环境中，`nian_tests.exe` 直接运行正常退出（`Total: 200`），连同 ngram runtime 的 CTest 为 2/2 通过。该状态仅代表核心引擎基线；Windows TSF 仍是 v0.4 平台适配工作。

## Unified Ranking Layer — CandidateRanker 与 ExpressionRanker Facade 已迁移

- ✅ `RankingFeature`：已实现 Dictionary、User、Position、Language Model、Expression、Context 六项 `[0, 1]` 正向 Feature 及清洗逻辑。
- ✅ `UnifiedRanker`：已实现唯一最终加权求和公式，并清洗有限非负权重。
- ✅ `FeatureExtractor`：已集中提取 Candidate / Expression 初始 `[0, 1]` Feature，并提供非拥有的 Candidate、Expression、Language Model Provider 合约；未注入 LM Provider 时 Language Model 与 Context Feature 为 `0`，不加载 `nian.nrgm`。
- ✅ `CandidateRanker` Facade：既有 API、学习频率注入、语言模型偏好方向和稳定排序均保留；内部委托一次 Feature 提取与一次统一评分，`CandidateScore` 缓存最终分数。
- ✅ `ExpressionRanker` Facade：保持 `SetHistory()` / `Rank()` API；`RankedExpression::score` 仅来自 `FeatureExtractor::extract_expression()` 与 `UnifiedRanker::score()`，使用稳定排序并且不会影响普通候选的评分。
- ⏳ 未来 `nian.nrgm`：本地部署资源固定为 `data/language/nian.nrgm`，生产 `.nrgm` 二进制通过 Release / 制品渠道分发且不提交 Git；由 runtime-owned `NrgmLanguageModelFeatureProvider` 持有加载运行时，非拥有注入 `FeatureExtractor`。原始证据校准到有限 `[0,1]`，缺模型／仅 OOV／无效数值为 `0.0`。仅 `RankingConfig::language_model_weight` 控制 LM，未来 Context Provider 同样对应 `context_score` / `context_weight`；不修改 Decoder、ExpressionProvider、`.ndict`、词加载、`RankingFeature` 或 `UnifiedRanker`。

## Expression Recommendation Engine — Phase 1–6 已完成

- ✅ Task 1 JSON 基础：私有严格 `expression_json.*` 已完成，并通过默认关闭的独立 `expression-recommendation-unit` CTest；不改动实时拼音流程、词典或既有表达 Provider / Ranker。
- ✅ Task 2 Context 基础：私有 `ScenarioDetector` 严格加载版本化规则、以复合证据/负关键词/阈值保守判定；`ExpressionContextAnalyzer` 复用且不修改 `EmotionDetector`，保留无场景的已识别情绪和强度。
- ✅ Task 3 知识与候选基础：`ExpressionKnowledgeBase` 严格加载且仅精确 `(scenario, emotion)` / 强度匹配受审映射，使用结构化 pair 避免控制字符碰撞，失败不污染已加载状态；表驱动真实加载测试覆盖 schema 拒绝、JSON 顺序、强度默认/边界和重载字段保持。`ExpressionCandidateGenerator` 按既有 Provider 格式生成、去重、写回 context emotion，并仅 Clamp 基础分数。新增 production success / complaint / thanks 的 `scenario.json` 与 `expression_map.json`，不改 `emoji.dict`、`kaomoji.dict`，不接入实时输入。
- ✅ Task 4 `ExpressionRecommendationEngine`：宿主显式对完整文本调用；临时加载三个受审 JSON 后原子替换状态，失败含文件名并保持旧状态；明确删除复制/移动值语义以保护 Analyzer 的非拥有 detector 指针；三组区分性失败目录验证 scenario/emotion/expression map 失败后的完整 `RankedExpression` 列表（text、expression、emotion、type、score、intensity、user_preference、顺序）不变；拒绝无场景、无情绪或非正强度 Context，不改变实时拼音 `CandidatePipeline`。
- ✅ Task 5 导入审计：`import_expression_sources.py` 只读五个固定外部源文件和显式传入的 `kaomoji.dict`，不会调用 `kaomoji_source.py` 或写生产数据；2026-07-31 实际审计为 raw/parseable 2,120、unique 1,405、production overlap 21、new 1,384、conflicts 715、missing trigger 5。仅在显式输出目录生成报告与人工审核 JSON，不自动导入。
- ✅ Task 6 兼容性验证：干净 focused CTest 为 1/1 通过，导入工具 pytest 为 2/2 通过，ngram / pyngram 基线为 74 passed、25 skipped；完整 `nian_tests` 目标现已在 Windows x64 环境恢复，直接运行正常退出（`Total: 200`），配合 ngram runtime 的 CTest 为 2/2 通过。
- ✅ 宿主接入与排序复用：宿主固定以 `LoadDataDirectory("data/expression")`、注入已有 `ExpressionRanker`、`Recommend(full_text)` 的顺序调用；新候选唯一经 `ExpressionRanker -> FeatureExtractor -> UnifiedRanker`，用户历史继续以正向 `user_score` 影响排序，不进入实时拼音 `CandidatePipeline`。
