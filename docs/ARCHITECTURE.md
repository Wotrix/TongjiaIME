# NianIME 架构

## 版本范围

当前发布版本为 **v0.2.4**。本版本覆盖核心引擎的统一排序、跨平台用户词典存储、整句表达推荐和 Windows x64 核心测试基线；不包含 Windows TSF COM/Text Service 等平台宿主实现。大型运行时词库与语言模型均通过本地部署或 Release 制品获取，不进入 Git 源码快照。

## 层次

```
各平台适配层（TSF / Cocoa / Android / iOS）

核心引擎不依赖任何平台 API；平台适配层通过 C ABI / Engine 接入。当前仓库只包含核心引擎，尚未包含 Windows TSF COM/Text Service、Cocoa、Android 或 iOS 的具体实现，因此核心测试通过不代表 TSF 宿主集成已完成。
  |
C ABI 对外接口（extern "C" + 不透明句柄）
  |
+---------------------+
|  核心引擎            |
|  Analyzer / Decoder  |
|  Dictionary / Ranker |
|  Language Model      |
+---------------------+
  |
基础工具层（字符串、编码、日志）
```

## 输入处理流程

```
用户输入拼音
  -> Analyzer（音节切分、模糊匹配、归一化）
  -> CandidateGenerator（查 .ndict 词典，生成候选）
  -> Decoder（DAG 构建 + Viterbi Top-K 搜索）
  -> CandidateRanker 兼容 Facade（FeatureExtractor → UnifiedRanker）
  -> stable ordered result
```

## 语言模型（v0.2 新增）

.ngram v1 二进制格式，在线 mmap 加载，零拷贝查询。
训练通过离线 Python 流水线完成；本地运行时资源路径为 `data/language/nian.nrgm`。生产 `.nrgm` 二进制不进入 Git，须从 Release / 制品渠道取得后通过 `tools/deploy_model.ps1` 部署。

详见 `language_model.md`。

## 运行时词库制品

`data/dictionary/runtime/core.ndict` 是大体积本地运行时词库，由 Release / 制品渠道分发，不进入 Git 历史。核心词典加载接口保持不变；开发或部署时将该文件放回同一路径即可。

## 用户词典存储

`UserDictionary` 只依赖纯 C++ 的 `IUserDictionaryStorage`，并将词频与最近使用时间作为 `UserEntry` 集合交给 Storage 加载和保存：

```text
UserDictionary
  ├── MemoryStorage（进程内快照；测试或宿主管理的内存状态）
  └── FileStorage（桌面 TSV 文件；兼容既有 UserDictionary(path) API）
```

核心排序读取仍通过既有 `IUserDictionary`，因此 `CandidateRanker`、Decoder 与 Session 主流程不依赖存储实现。Session 的默认用户词典仍为纯内存，未在本次改造中引入平台路径或宿主配置。未来 Android 可实现 SQLite/JNI Storage；iOS 可实现 SQLite、Core Data 或 App Group Storage，且无需修改核心层或 TSV 词典格式。

## 表达推荐基础（Task 1–5）

`src/input/expression/expression_json.*` 是表达推荐后续知识文件的私有、无 I/O JSON 基础层：游标解析器只在字符串外跳过 JSON 空白，要求对象键唯一且分隔符完整，数字仅通过 `std::strtod` 接受有限值，并处理 JSON 转义、UTF-16 surrogate pair 与 UTF-8 校验。它不调用或改变 `Analyzer`、`CandidatePipeline`、Decoder/DAG/Viterbi、`ExpressionProvider`、`ExpressionRanker`、`CandidateRanker`、`UnifiedRanker` 或用户词典。

Task 2 在同一私有目录增加 `ScenarioDetector`、`ScenarioResult`、`ExpressionContext` 和 `ExpressionContextAnalyzer`。场景规则加载先完成完整临时校验，再原子替换有效规则；检测按规则数据顺序累计不同关键词的弱证据与完整复合模式的强证据，负关键词直接使规则失效，分数相同保留先出现的规则。Analyzer 不修改 `EmotionDetector` API：它从对象形式 `emotion.json` 重建临时检测器，将结果规范化，并保留独立情绪的强度；只有 `ExpressionRecommendationEngine` 才拒绝无场景 Context。

Task 3 新增 `ExpressionKnowledgeBase` 和 `ExpressionCandidateGenerator`。知识库从受审版本化 `expression_map.json` 临时解析并仅在完整校验后替换状态：每个非空 `(scenario, emotion)` 唯一，表达条目仅允许 `emoji` / `kaomoji`、有限 `[0,1]` 分数和可选 `[1,3]` 强度范围。`Find()` 仅精确匹配场景与情绪，在强度范围内按 JSON 顺序返回，绝不做 emotion-only fallback。生成器把 emoji 格式化为 append、kaomoji 格式化为 suffix，按表达值首见顺序去重，并只传递经 `ClampUnitScore` 清洗的基础分数；它不乘强度或历史。`ExpressionRecommendationEngine` 将这些候选交给未改动的 `ExpressionRanker -> FeatureExtractor -> UnifiedRanker` 取得唯一最终分数。

Task 4 新增 `ExpressionRecommendationEngine`，但它不是实时拼音链的一环：只有取得完整文本的宿主显式构造并调用它。`LoadDataDirectory()` 用 `std::filesystem::path` 拼接 `scenario.json`、`emotion.json` 与 `expression_map.json`，分别在临时 detector/analyzer/knowledge base 中加载；任一失败返回含文件名的错误且不覆盖原有效状态，全部成功后才移动替换成员并将 Analyzer 重新绑定到成员 detector。`Recommend()` 只在文本非空、已设置 `ExpressionRanker`、Context 含场景和情绪且强度为正时继续；它按 `Analyze -> Find -> Generate -> ExpressionRanker::Rank` 依序执行。排序路径唯一为 `ExpressionRanker -> FeatureExtractor -> UnifiedRanker`，没有 engine 私有评分或实时 `CandidatePipeline` 集成。

Task 5 的 `tools/expression_builder/import_expression_sources.py` 是完全脱离生产转换路径的只读离线审计器。它的唯一输入是 `custom_phrase_dict_data.txt`、`Temreg_dict_data.txt`、`lmeee_dict_data.txt`、`sougou_dict_data.txt`、`A_kaomoji_dict_data.txt` 和调用方显式指定的当前 `kaomoji.dict`；它不导入 `kaomoji_source.py`、不推断情绪/场景/分数，也不写 `data/expression` 或源目录。审计以固定来源顺序解析、按精确表达首见去重，将后续记录计为冲突；每个去重项输出为 `unclassified` 且 `need_review: true`。输出边界固定为 `--output-dir/expression_import_report.json` 与 `--output-dir/expression_review.json` 两个确定性 UTF-8 JSON，便于人工审核而不改变生产词典。
顶层 CMake 的 `NIAN_BUILD_EXPRESSION_RECOMMENDATION_TESTS` 默认关闭；开启时只注册独立的 `expression-recommendation-unit` CTest，用于验证 JSON、场景/Context、KnowledgeBase 与 Generator，并链接既有 `nian_core`。该目标以 UTF-8 编译并在源码根目录运行，以读取受控 JSON fixture；不接管 `tests/CMakeLists.txt`，因此遗留完整测试列表对缺失 `tests/unit/test_expression.cpp` 的配置失败仍保持可见。

## 约束

- 核心层仅 C++17 + STL，禁止平台 API
- 零 UI、零系统 IO（接口注入）
- C ABI 对外接口
- 单向分层依赖

## Unified Ranking Layer（Feature 模型与评分核心）

```text
Candidate or ExpressionCandidate
  -> FeatureExtractor
  -> RankingFeature (six positive [0,1] values)
  -> UnifiedRanker (the only final score formula)
  -> CandidateRanker or ExpressionRanker compatibility facade
  -> stable ordered result
```

`src/input/ranker/ranking_feature.*` 已提供 `RankingFeature`（Dictionary、User、Position、Language Model、Expression、Context 六项 `[0, 1]` 正向 Feature）和 `RankingConfig`（有限非负权重）的清洗模型。`src/input/ranker/unified_ranker.cpp` 已提供唯一的最终加权求和实现，构造时清洗配置，评分时清洗 Feature。

普通候选仍由 `CandidateRanker` 对外承接，但它现在是兼容 Facade：保留既有构造、评分和排序 API，每个候选只经过一次 `FeatureExtractor::extract_candidate()` 和一次 `UnifiedRanker::score()`。Facade 将旧 `RankingWeights` 映射到统一配置，使用 `CandidateScore::final_score` 缓存最终值，写回原始 Feature 诊断，并通过 `std::stable_sort` 保留同分候选的 Decoder 顺序。

`src/input/ranker/feature_extractor.*` 位于 Feature 与最终加权之间：它从 Candidate 或 Expression 上下文提取初始正向 `[0, 1]` Feature，并允许通过 `ICandidateFeatureProvider`、`IExpressionFeatureProvider` 和 `ILanguageModelFeatureProvider` 追加 Feature。`CandidateRanker` 对旧 `ILanguageModel` 持有私有适配器，将有限且非正的对数概率映射为 `exp(log_probability)` 的 `[0, 1]` Feature；没有模型时 LM Feature 为 `0`。未来 `NrgmLanguageModelFeatureProvider` 由 runtime 拥有并持有已加载的 `nian.nrgm`；它以非拥有引用注入 `FeatureExtractor`，将原始证据校准为有限 `[0,1]`，缺模型、仅 OOV 或无效数值返回 `0.0`。`UnifiedRanker` 不执行模型 I/O，且仅 `RankingConfig::language_model_weight` 控制 LM 影响；未来 Context Provider 对 `context_score` / `context_weight` 使用同一模式。Provider 指针均为非拥有引用，调用方负责其生命周期。

`ExpressionRanker` 也是同一评分核心的兼容 Facade，公开 `SetHistory()` / `Rank()` API 保持不变。它为每个表达式调用 `FeatureExtractor::extract_expression()`，并只用 `UnifiedRanker::score()` 写入 `RankedExpression::score`；其私有配置 `{0.0, 2.0, 0.0, 0.0, 1.0, 0.0}` 保留历史偏好和基础分 × 强度的正向影响。ExpressionHistory 仅作为本实例的输入，表达式排序不会改变普通候选的评分；同分表达式由 `std::stable_sort` 保留 Provider 顺序。此迁移没有修改 Decoder、Pipeline、DAG/Viterbi、`.ndict`、词库加载、UserDictionary Storage 或 ExpressionProvider。

## Expression Recommendation Engine（Phase 1–6 已完成）

`ExpressionRecommendationEngine` 只供已取得完整文本的宿主显式调用，不接入实时拼音输入路径。数据流为：`Host full text -> ExpressionRecommendationEngine -> ExpressionContextAnalyzer (EmotionDetector + ScenarioDetector) -> ExpressionKnowledgeBase -> ExpressionCandidateGenerator -> existing ExpressionRanker -> FeatureExtractor -> UnifiedRanker -> RankedExpression`。`LoadDataDirectory()` 以 `std::filesystem::path` 组合 `scenario.json`、`emotion.json`、`expression_map.json`，先在临时对象中加载，任一失败返回包含对应文件名的错误并保留旧有效状态；仅全部成功才替换成员并重新绑定 Analyzer 的 ScenarioDetector 指针。引擎明确不是值类型：复制/移动构造与赋值均删除，避免 `ExpressionContextAnalyzer` 复制非拥有指针后指向另一实例的 `ScenarioDetector`。该引擎保留 `ExpressionProvider` 与 `ExpressionRanker` 的公开 API；普通 `CandidatePipeline`、Decoder、DAG/Viterbi、UserDictionary Storage、`.ndict`、`nian.nrgm` 均不在范围内。

Context 以规范化 `emotion`、`scenario`、`intensity` 与可解释 `keywords` 描述完整句子。引擎拒绝空文本、未设置 ranker、无场景、无情绪或非正强度；无足够证据的技术中性文本返回空推荐。JSON 数据契约由三个 version 1 文件组成：`emotion.json` 定义情绪规则、`scenario.json` 定义保守场景规则、`expression_map.json` 定义非空精确 `(scenario, emotion)` 映射，并约束 emoji / kaomoji 类型、`[0,1]` 基础分和 `[1,3]` 强度区间。production 规则只覆盖保守的 `success`、`complaint`、`thanks`，不自动扩充现有 `emoji.dict`、`kaomoji.dict`。

未来宿主接入顺序固定为：创建引擎后调用一次 `LoadDataDirectory("data/expression")`，注入已有 `ExpressionRanker`，再以完整文本调用 `Recommend(full_text)`。新候选唯一通过现有 `ExpressionRanker -> FeatureExtractor -> UnifiedRanker` 获得最终分数，历史偏好继续作为独立 `user_score`，不重复计权；没有实时 `CandidatePipeline` 调用点，也没有第二套最终评分。外部颜文字工具只读五个固定来源并只在显式 `--output-dir` 创建两份审核 JSON，绝不自动写 `emoji.dict`、`kaomoji.dict`、`.ndict` 或 `.nrgm`。完整规格见 `docs/superpowers/specs/2026-07-30-expression-recommendation-engine-design.md`。

## 合并后验证与已知限制

截至 2026-07-31，Phase 6 干净配置的表达推荐定向 CTest 为 `1/1 passed`，导入审计 pytest 为 `2/2 passed`；ngram / pyngram Python 基线为 `74 passed, 25 skipped`，ngram runtime CTest 为 `1/1 passed`。`src/input/language/composite_language_model.h` 已恢复其既有 `CompositeModelEntry`、`CompositeLMConfig` 和 `CompositeLanguageModel final : public ILanguageModel` 契约，使 `nian_core` 的复合语言模型实现重新具备可编译的公开接口。完整 `nian_tests` CMake 目标已恢复：移除了不存在的源文件注册，并将测试 fixture 同步到当前资源与 `.ndict` 格式。在 Windows x64 MSVC 环境中，`nian_tests.exe` 直接运行正常退出（`Total: 200`），连同 ngram runtime 的 CTest 为 `2/2 passed`。该验证仅覆盖核心引擎；TSF 平台实现仍不在当前仓库。当前本地部署资源为 `data/language/nian.nrgm`，但它仍只通过 Provider 合约预留给未来排序运行时接入；Unified Ranking 尚未加载或注入该模型。生产二进制不由 Git 跟踪。
