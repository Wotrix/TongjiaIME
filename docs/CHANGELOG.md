# 变更日志

## Unreleased — 核心测试基线恢复与 Windows x64 验证

- **词库制品分发** — `data/dictionary/runtime/core.ndict`（约 343 MiB）改为本地/Release 制品，不再提交 Git；开发环境可保留该文件，Git 将忽略它。
- **测试配置与夹具同步** — 移除 `nian_tests` 中不存在的测试源文件引用；将词典资源、`.ndict` 稀疏终止记录、简拼记录及九键输入断言同步到当前运行时契约，避免过期 fixture 与资源重命名导致的假失败。
- **Windows x64 复核** — 清理并重建 `nian_core` 后，`nian_tests.exe` 直接运行正常退出（`Total: 200`）；构建 `nian_tests` 与 `nian_ngram_runtime_eval` 后，CTest 为 2/2 通过。Python 基线为 74 passed、25 skipped。
- **范围边界** — 未修改 Expression、Ranking、Language Model、Dictionary 的业务实现；本仓库没有 Windows TSF COM/Text Service 源码，以上验证不等同于 TSF 平台适配完成。

## Unreleased — 表达推荐基础（Phase 1–6）

### Task 6

- **兼容性复核与交付说明** — 2026-07-31 使用干净 MSVC/Ninja 配置复核 `expression-recommendation-unit` CTest 为 1/1 通过，导入审计 pytest 为 2/2 通过，ngram / pyngram 基线为 74 passed、25 skipped。`NIAN_BUILD_TESTS=ON` 仍在既有 `tests/CMakeLists.txt` 的 `unit/test_expression.cpp` 缺失处配置失败；`unit/test_composite_language_model.cpp` 条目仍保留，未修改、隐藏或以 stub 绕过。
- **宿主接入与数据契约** — 宿主只在获得完整文本后调用：一次 `LoadDataDirectory("data/expression")`、注入已有 `ExpressionRanker`、再执行 `Recommend(full_text)`。三个 version 1 JSON（`emotion.json`、`scenario.json`、`expression_map.json`）分别承载情绪规则、保守场景规则及精确 `(scenario, emotion)` 表达映射；最终评分仍唯一经 `ExpressionRanker -> FeatureExtractor -> UnifiedRanker`，不进入实时 `CandidatePipeline`。
- **只读审计边界复核** — 实际审计统计为 raw/parseable 2,120、unique 1,405、production overlap 21、new 1,384、conflicts 715、missing trigger 5；工具仅在 `--output-dir` 写入两份审核 JSON，绝不自动写 `emoji.dict`、`kaomoji.dict`、`.ndict` 或 `.nrgm`。

### Task 5

- **只读颜文字导入审计** — 新增仅使用 Python 标准库的 `tools/expression_builder/import_expression_sources.py` 及定向 pytest。它只读取五个固定外部源基名和命令行指定的 `kaomoji.dict`，不调用、导入或修改 `kaomoji_source.py` 转换路径，也不写入 `data/expression`。
- **确定性报告与人工审核** — 按固定来源顺序解析、精确表达首见去重并记录冲突；仅在 `--output-dir` 创建 `expression_import_report.json` 与 `expression_review.json`，所有条目均标记 `need_review: true`、分类为 `unclassified`。报告 JSON 使用 UTF-8、`ensure_ascii=False`、2 空格缩进及末尾换行。
- **TDD 与实际审计** — 2026-07-31 先以缺失模块确认 pytest collection RED，GREEN 后 2/2 通过。对 `C:\Users\Wotrix\Desktop\data` 的实际审计得到 2,120 条原始/可解析记录、1,405 条去重表达、1,384 条新表达、715 次冲突及 5 条缺少 trigger 的记录；生成物保留在已忽略的 `build/expression-import-audit`，`kaomoji.dict`、`emoji.dict` 与 CMake 测试定义均未修改。

### Task 4

- **宿主显式推荐引擎** — 新增 `ExpressionRecommendationEngine`；只由拥有完整文本的宿主显式调用，未接入实时拼音 `CandidatePipeline`。`Recommend()` 严格门控空文本、缺失 ranker、无场景、无情绪及非正强度 Context，随后依序查知识库、生成候选，并仅委托既有 `ExpressionRanker -> FeatureExtractor -> UnifiedRanker` 排序；未增加第二套最终评分。
- **原子目录加载与生命周期** — `LoadDataDirectory()` 使用 `std::filesystem::path` 组合并在临时 `ScenarioDetector`、`ExpressionContextAnalyzer`、`ExpressionKnowledgeBase` 中加载 `scenario.json`、`emotion.json`、`expression_map.json`；任一失败的错误消息含失败文件名，旧有效状态不被覆盖。移动完成后重新绑定 Analyzer 的内部 `ScenarioDetector` 指针。`ExpressionRecommendationEngine` 明确删除复制/移动构造与赋值，禁止复制 Analyzer 的非拥有 detector 指针而产生悬空引用。
- **受控映射校正** — production success 的 `🎉` 允许强度 `1.0` 起推荐；complaint 的受信任场景 hint 收敛为 `anger`，从而与既有保守 Context Analyzer 和 Task 4 明确输入一致，不修改 Analyzer 或排序实现。
- **TDD 与验证** — 2026-07-30 先新增编译期值语义断言并确认 focused target RED；GREEN 后，独立 CTest `expression-recommendation-unit` 1/1 通过，direct executable 33/33 OK。失败重载用三个区分性目录分别拒绝 scenario、emotion、expression map；每个错误含对应文件名，并用会暴露提前场景替换的探针逐字段比较完整 `RankedExpression` 列表（text、expression、emotion、type、score、intensity、user_preference、顺序）保持不变。
### Task 3

- **表达知识库与受审映射** — 新增 `ExpressionKnowledgeBase`，严格校验 version 1 的 `mappings`、唯一 `(scenario, emotion)`、emoji/kaomoji 类型、`[0,1]` 有限分数及 `[1,3]` 强度边界；唯一 pair 使用结构化键，含 `\u001f` 的不同 pair 不会碰撞；失败重载保留既有有效状态，查询仅精确场景+情绪并保留 JSON 顺序。
- **候选生成** — 新增 `ExpressionCandidateGenerator`；emoji 使用既有 append 格式 `text + " " + value`，kaomoji 使用 suffix 格式 `text + "(" + value + ")"`，按表达值首见顺序去重并只设置基础 `[0,1]` 分数，不重复乘强度或历史。
- **受控生产数据** — 新增仅含 success / complaint / thanks 的 `data/expression/scenario.json` 与 `data/expression/expression_map.json`；未修改 `emoji.dict`、`kaomoji.dict` 或实时输入路径。
- **定向验证** — `expression-recommendation-unit` 以表驱动 fixture 经真实加载覆盖知识图的严格 schema 拒绝、JSON 顺序、默认/包含性强度边界、失败重载字段保持和控制字符 pair；候选覆盖格式、去重、情绪写回与基础分 Clamp。最终排序仍留给既有 `ExpressionRanker -> FeatureExtractor -> UnifiedRanker`，Task 4 宿主引擎尚未实现。

### Task 2

- **保守场景规则** — 新增私有 `ScenarioDetector` 与 `ScenarioResult`，严格加载版本化 `scenario.json`；关键词仅提供弱证据，完整复合模式提供强证据，负关键词直接抑制，阈值与输入文件顺序保证保守且稳定的命中结果。
- **上下文分析** — 新增 `ExpressionContext` 与 `ExpressionContextAnalyzer`，以临时 `EmotionDetector` 读取既有对象形式 `emotion.json`，将旧标签规范化为 Context 标签，并在无场景时保留已识别的情绪及强度；没有新增 `ExpressionRecommendationEngine` 或候选生成。
- **定向验证** — 既有 `expression-recommendation-unit` 扩展为解析器与 Context 测试；MSVC 目标显式 UTF-8 编译、CTest 在源码根目录运行以读取受控 fixture。2026-07-30 为 1/1 通过，完整遗留测试列表的缺失源文件阻塞仍保持可见。

## Unreleased — 表达知识 JSON 基础

### Task 1

- **严格 JSON 读取器** — 新增私有 `src/input/expression/expression_json.*`：支持 null、布尔值、有限数字、字符串、数组和对象；严格拒绝尾随数据、重复键、错误分隔符、非有限数字、无效 UTF-8 与不完整的 UTF-16 surrogate pair，并将 Unicode 转义编码为 UTF-8。
- **最小值接口** — 提供 `json::Value` 的类型查询、受类型约束访问器及透明比较 `Find(std::string_view)`，解析错误或空输出指针均返回非空错误信息。
- **定向测试开关** — `NIAN_BUILD_EXPRESSION_RECOMMENDATION_TESTS` 默认 `OFF`；打开后构建 `nian_expression_recommendation_tests` 并注册 `expression-recommendation-unit`，独立链接 `nian_core`，不修改 `tests/CMakeLists.txt`。
- **验证与既有阻塞** — 2026-07-30，定向 CTest 1/1 通过。完整遗留测试列表仍因 `tests/unit/test_expression.cpp` 缺失而配置失败；该失败未被删除、隐藏或替代。

## Unreleased — Expression Recommendation Engine 第一阶段设计

### 设计规格

- **宿主显式整句推荐** — 已确认 `ExpressionRecommendationEngine` 只在宿主拥有完整文本时调用，不接入实时拼音 `CandidatePipeline`。
- **增量架构** — 设计新增 Context Analyzer、ScenarioDetector、ExpressionKnowledgeBase、CandidateGenerator 和 Recommendation Engine；最终表达排序继续只经 `ExpressionRanker`、`FeatureExtractor` 与 `UnifiedRanker`。
- **数据与导入边界** — 设计 `scenario.json`、`expression_map.json` 和只读导入审计工具；不会覆盖 `emoji.dict`、`kaomoji.dict`、`.ndict` 或生产模型。
- **测试与既有阻塞** — 设计新增表达推荐定向单测；完整 C++ 测试目标现有缺失源文件的问题继续保留并单独报告。

## Unreleased — 合并后文档与验证状态

### 文档与验证

- **合并后验证基线** — 2026-07-30 已验证 Python `74 passed, 25 skipped`、ngram runtime CTest `1/1 passed`，以及 13 项 Unified Ranking 与 4 项 UserDictionary Storage 定向 C++ 检查。
- **CompositeLanguageModel 头文件恢复** — 恢复了被提交 `f95165f` 遗漏的完整 `src/input/language/composite_language_model.h`，其中包含 `CompositeModelEntry`、`CompositeLMConfig` 和 `CompositeLanguageModel final : public ILanguageModel` 的既有契约；未修改 `.cpp` 行为、语言模型格式或数据。
- **语言模型资源边界** — 本地部署资源为 `data/language/nian.nrgm`；`models/production/*.nrgm` 不再由 Git 跟踪，必须通过 Release / 制品渠道获取后再部署。`nian.nrgm` 的 Feature Provider 边界已预留，但统一排序层尚不加载该模型。

## Unreleased — 用户词典跨平台存储抽象

- **IUserDictionaryStorage** — 核心层的用户词典加载/保存抽象，保持 C++17 + STL 接口
- **MemoryStorage** — 深拷贝内存快照，支持测试与宿主管理的内存持久化
- **FileStorage** — 延续既有四列 TSV 格式、损坏行跳过与原子替换保存行为
- **UserDictionary Storage 注入** — 新增 `shared_ptr<IUserDictionaryStorage>` 构造入口；`UserDictionary(path)` API 保持兼容
- **测试** — 覆盖 MemoryStorage、FileStorage 恢复、旧路径 API 与 CandidateRanker 读取恢复后的用户词频
- **边界** — 未修改 CandidateRanker、Decoder、Session 默认内存行为、词典格式、语言模型或表达式系统；Android/iOS Storage 仅预留后续适配点

## v0.2.4 — 2026-07-30

### Unified Ranking Layer 评分核心

- **RankingFeature / RankingConfig** — 新增六项正向 Feature 与六项权重；非有限或非正 Feature 清零、Feature 上限截为 `1.0`，非有限或非正权重清零。
- **UnifiedRanker** — 新增唯一最终加权求和实现；构造时清洗配置、评分时清洗 Feature。
- **FeatureExtractor / Provider Contracts** — 集中提取候选和表达式的初始 `[0, 1]` 正向 Feature，并新增非拥有的 Candidate、Expression、Language Model Provider 边界；未注入 LM Provider 时 Language Model 与 Context Feature 为 `0`。
- **未来模型加载边界** — 当前统一层不加载 `nian.nrgm`；后续由 runtime-owned `NrgmLanguageModelFeatureProvider` 持有运行时、非拥有注入 `FeatureExtractor`，缺模型／仅 OOV／无效数值返回 `0.0`，且只由 `RankingConfig::language_model_weight` 控制影响。
- **测试注册与已知阻塞** — `test_unified_ranker.cpp`、ranker-v2、category 与 ninekey 的现有测试符号均在 `nian_tests` runner 中真实 `register_test`；完整 `nian_tests` CMake 配置目前仍受既有 `test_expression.cpp` 与 `test_composite_language_model.cpp` 缺失阻塞，未在本任务隐藏或替代。
- **CandidateRanker 兼容 Facade** — 保持四个构造函数、两个 `rank` overload 与两个 `score` overload；每次候选评分只提取一次 `RankingFeature` 并调用一次 `UnifiedRanker`，不再保有最终加权公式。
- **配置映射与诊断** — 旧 `RankingWeights` / `RankerConfig` 布局保持不变，确定性映射到 Feature 提取和 Unified Ranking 配置；`CandidateScore::total()` 改读缓存 `final_score`，旧诊断字段仍可用。
- **学习与语言模型兼容** — 学习频率仅经注入的 `IUserDictionary::get_frequency` 读取；旧 `ILanguageModel` 在 Facade 内部适配成正向 `[0, 1]` Provider，保留偏好顺序；无模型时 LM Feature 为 `0`。
- **ExpressionRanker 兼容 Facade** — 保持 `SetHistory()` / `Rank()` 公开 API；每个表达式通过 `FeatureExtractor::extract_expression()` 提取 Feature，并只由 `UnifiedRanker::score()` 产生 `RankedExpression::score`。配置 `{0.0, 2.0, 0.0, 0.0, 1.0, 0.0}` 保留基础分 × 强度和历史偏好的正向效果，`std::stable_sort` 保留同分 Provider 顺序；表达式排序不会改变普通 CandidateRanker 的分数。
- **行为边界** — 未修改 Decoder、Pipeline、DAG/Viterbi、`.ndict`、词库加载、UserDictionary Storage 或 ExpressionProvider。

## v0.2.3 — 2026-07-29

### ndict 格式优化、Ranker 可调权重、九键输入支持

#### ndict 格式优化
- **SparseTerminal** — Terminal 段落从每状态分配改为仅词条终点分配，130 MB -> 17 MB
- **PrefixTopKRange 紧凑化** — 去掉 2 字节无填充，65 MB -> 49 MB
- **JianpinIndex 紧凑化** — entry_index uint64 -> uint32，去掉无填充，80 MB -> 56 MB
- **core.ndict**: 521 MB -> 343 MB（-34%），tech.ndict: 4.3 MB -> 2.7 MB

#### Ranker 稳定化
- **RankerConfig** — RankingWeights 公开别名，7 个权重全可调
- **Benchmark 系统** — enchmarks/ 目录，字典基准 122ms 加载 / 5-14us 查询，流水线 57K qps
- **ranker_v2_test** — 7 项新测试覆盖权重、ngram 排序、长度惩罚、配置兼容性
- **排序文档** — docs/ranking.md

#### 九键输入支持
- **IDict::search_ninekey** — 新增接口，默认空实现
- **StaticDictionary** — DAT Trie NFA 多路径搜索实现
- **LexiconDict** — 基础实现
- **CompositeDictionary** — 委托实现
- **ninekey_test** — 6 项测试覆盖

#### 其他
- data/core.dict -> data/seed.dict 改名，消除误导

## v0.2 — 2026-07-29

### 语言模型基础设施与生产词典运行时

- **.ndict 生产词典** — 正式词库运行时可加载（core.ndict / tech.ndict）
- **.ngram v1 格式** — 二进制语言模型格式，mmap 加载，零拷贝查询
- **NgramBuilder** — 离线 N-gram 训练流水线（计数、MLE 概率、编译）
- **pyngram 独立包** — Python .ngram 编译器、校验器、运行时查询 API
- **C++ NgramLoader 验证** — cmake + ninja + ctest 通过
- **CandidateRanker 语言模型集成** — language_weight=0.4 通过验证
- **中文 Wikipedia 语料流水线** — 流式抽取、确定性分词、去重、分区
- **nian.nrgm** — 50K 页 Wikipedia 训练模型（76 MB, 194K 词汇, PPL 363）
- **历史验证记录** — 当时记录为 75 项 Python 测试与 C++ ctest 通过；当前可复现的合并后验证基线见 Unreleased（Python `74 passed, 25 skipped`、ngram runtime CTest `1/1 passed`）。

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
- **历史测试记录** — 曾记录为 152 项测试通过；当前完整 `nian_tests` 目标无法因既有缺失源文件进行全量复核，现行可复现验证基线见 Unreleased。

### 技术栈

- C++17 + STL，零平台依赖
- MSVC 构建，Ninja 生成器
- C ABI 对外接口 (`extern "C"`)

### 已知限制

- 当前嵌入词典仅包含 217 条测试数据
- 平台适配层（TSF / macOS / Android）尚未实现
- AI 和语音模块就绪但未激活
