# 开发指南

## 开发流程

```text
feature branch → commit → test → merge main
```

## 工作流程
1. 从 main 创建 feature 分支
2. 编写代码和测试
3. 运行与变更范围匹配的测试，并如实记录已知全量测试阻塞
4. 合并到 main

## 发布版本

当前发布版本为 **v0.2.4**，并以顶层 `CMakeLists.txt` 的 `PROJECT_VERSION` 作为构建版本的唯一来源。GitHub Release 仅发布源码快照；`data/dictionary/runtime/core.ndict` 与 `data/language/nian.nrgm` 仍需通过本地或制品渠道部署。

## 构建（C++）
```powershell
cmake -B build -GNinja -DNIAN_BUILD_NGRAM_RUNTIME_EVAL=ON
ninja -C build nian_ngram_runtime_eval
ctest --test-dir build -R ngram-runtime-eval
```

## 本地运行时词库

`data/dictionary/runtime/core.ndict` 是本地/Release 提供的大体积词库制品，已被 Git 忽略。需要真实大词库时，将制品放置在该路径；不要将其加入提交。

## 测试
```powershell
# Python 全量测试
python -m pytest tools/ngram_builder/tests pyngram/tests -q

# C++ CTest（需要 cmake + ninja 配置）
ctest --test-dir build -R ngram-runtime-eval
```

截至 2026-07-31 的验证状态：Python `74 passed, 25 skipped`；在 Windows x64 MSVC 环境中，`nian_tests.exe` 直接运行正常退出（`Total: 200`），构建 `nian_tests` 与 `nian_ngram_runtime_eval` 后 CTest 为 `2/2 passed`。

完整 C++ 测试应在 x64 Developer Command Prompt（或已加载 `VsDevCmd.bat -arch=x64 -host_arch=x64` 的 shell）中执行，避免将 x86 SDK/运行库混入 x64 链接：
```powershell
cmake -S . -B build -G Ninja -DNIAN_BUILD_TESTS=ON -DNIAN_BUILD_NGRAM_RUNTIME_EVAL=ON
cmake --build build --target nian_tests nian_ngram_runtime_eval --parallel 4
ctest --test-dir build --output-on-failure
.\build\tests\nian_tests.exe
```

测试配置只登记仓库中实际存在的测试源文件；`.ndict` fixture 必须使用当前 `SparseTerminal`、PrefixTopK 与 Jianpin 记录布局。若出现疑似对象布局错配、堆损坏或异常指针值，先清理并完整重建 `nian_core` 与依赖的测试目标，禁止混用不同架构、不同头文件版本或陈旧对象文件。以上步骤验证核心引擎，不覆盖 Windows TSF COM/Text Service 等尚未实现的平台适配层。

`UserDictionary` 可继续使用 `UserDictionary(path)` 完成 TSV 文件持久化，也可注入 `std::shared_ptr<IUserDictionaryStorage>`。默认 Session 行为不变，仍使用不带 Storage 的内存词典；Android/iOS 的 SQLite、JNI、Core Data 与 App Group 适配应在宿主层实现对应 Storage。

# Demo
.\build-debug\demo\nian_demo.exe
```

## 项目结构

```text
src/
├── base/         ← 基础工具（Unicode、Hash、Logger）
├── core/         ← 引擎内核（Engine、Session、Config）
├── engine/       ← 核心引擎（Split、Dict、Direct）
├── input/        ← 输入层
│   ├── analyzer/ ← 输入分析（音节、模糊、规范化）
│   ├── candidate/← 候选生成
│   ├── decoder/  ← DAG / Viterbi 解码
│   ├── lexicon/  ← 词库（Trie、Loader）
│   ├── pipeline/ ← 候选管线编排
│   ├── pinyin/   ← 拼音引擎（Trie、Splitter、Fuzzy）
│   ├── ranker/   ← 候选排序、Feature 提取与统一评分
│   └── userdict/ ← 用户词典（Storage 抽象、MemoryStorage、FileStorage）
├── ai/           ← AI 扩展层
├── voice/        ← 语音扩展层
└── c_api/        ← C ABI 对外接口

include/          ← 公共头文件

tests/unit/       ← 单元测试（自定义框架，无 gtest 依赖）

tools/
├── demo/             ← CLI Demo
├── nlf_builder/      ← NLF 离线词库构建器
├── ngram_builder/    ← N-gram 语言模型训练流水线
├── ngram_runtime_eval/ ← C++ 运行时评估器
└── ngram_benchmark/  ← Python 语言模型 benchmark

pyngram/              ← 独立语言模型包（.ngram 编译、校验、查询）

data/dictionary/generated/   ← 正式词库（2M+ 条，不提交到 Git）
data/language/               ← 本地部署语言模型资源（`nian.nrgm` 不提交到 Git）
models/production/           ← 生产模型工作目录（`.nrgm` 二进制不提交到 Git）
third_party/      ← 第三方上游词库源数据
docs/             ← 项目文档
```

## 项目规则

开发规则见 `.codex/rules.md`（中文提交、文档同步更新、版本号管理）。

## 核心铁则

1. 核心层仅允许 C++17 + STL，禁止平台专属 API
2. 零 UI、零系统 IO：系统能力通过接口注入 + 回调提供
3. 对外接口遵循 C ABI：`extern "C"` + 不透明句柄
4. 单向分层依赖，异步回调，统一错误码
5. 语言模型使用 .ngram v1 格式，离线训练（pyngram），在线 mmap 加载
6. 大型模型资源不提交 Git 历史；`models/production/*.nrgm` 与 `data/language/nian.nrgm` 均必须保持忽略。通过 GitHub Releases、Git LFS 或受控制品渠道提供，并用 `tools/deploy_model.ps1` 部署到本地运行时目录

## Ranking Layer 增量开发

统一数据流固定为：`Candidate or ExpressionCandidate -> FeatureExtractor -> RankingFeature（六项正向 `[0,1]`）-> UnifiedRanker（唯一最终公式）-> CandidateRanker 或 ExpressionRanker 兼容 Facade -> stable ordered result`。开发或重构不得在 Facade、Provider 或调用方增加第二套最终评分公式。

Unified Ranking Layer 的 Feature 模型和唯一最终公式位于 `src/input/ranker/ranking_feature.*` 与 `src/input/ranker/unified_ranker.*`；`src/input/ranker/feature_extractor.*` 负责集中提取候选与表达式的初始正向 `[0, 1]` Feature。开发时先在 `tests/unit/test_unified_ranker.cpp` 编写直接单元测试，覆盖正向加权求和、权重切换的相对排序、NaN/Inf/负值清洗，以及默认或注入 Language Model Provider 的提取行为；随后通过 `tests/CMakeLists.txt` 和 `tests/unit/test_main.cpp` 注册。

`ICandidateFeatureProvider`、`IExpressionFeatureProvider` 和 `ILanguageModelFeatureProvider` 都以非拥有指针注入，调用方必须让 Provider 比 `FeatureExtractor` 存活更久。`CandidateRanker` 是对普通候选的兼容 Facade：保持四个构造函数、两个 `rank` overload 和两个 `score` overload，不得在其中重新实现最终加权公式；必须由一次 Feature 提取和一次 `UnifiedRanker::score()` 生成 `CandidateScore::final_score`。只可通过注入的 `IUserDictionary::get_frequency` 读取学习事实，并保留稳定排序。旧 `ILanguageModel` 必须在 Facade 内部转为正向 `[0, 1]` Provider；无模型时 Feature 为 `0`。未来 `NrgmLanguageModelFeatureProvider` 必须由 runtime 拥有并持有已加载的 `nian.nrgm`，非拥有注入 `FeatureExtractor`，把原始证据校准为有限 `[0,1]`；缺模型、仅 OOV 或无效数值返回 `0.0`。只有 `RankingConfig::language_model_weight` 能控制 LM 影响；Context Provider 以相同方式对应 `context_score` / `context_weight`。

`ExpressionRanker` 也不得保留本地总分公式：保持 `SetHistory()` / `Rank()` 签名不变，为每项表达式以 `ExpressionHistory` 偏好调用一次 `FeatureExtractor::extract_expression()` 和一次 `UnifiedRanker::score()`，将结果写入 `RankedExpression::score`。它使用 `{0.0, 2.0, 0.0, 0.0, 1.0, 0.0}` 配置并以 `std::stable_sort` 保留同分 Provider 顺序。表达式排序不得改变普通 `CandidateRanker` 的评分状态，也不得引入 `original_text` 特殊规则。不得通过修改 Decoder、Pipeline、DAG/Viterbi、`.ndict`、词库加载、UserDictionary Storage 或 `ExpressionProvider` 来完成迁移。

## 表达推荐定向验证（Phase 1–6）

严格 JSON 读取器位于 `src/input/expression/expression_json.*`；Task 2 的 `ScenarioDetector` 与 `ExpressionContextAnalyzer` 提供私有 Context 基础层，Task 3 的 `ExpressionKnowledgeBase` 与 `ExpressionCandidateGenerator` 读取受审映射并产生待排序的旧式 `ExpressionCandidate`；Task 4 的 `ExpressionRecommendationEngine` 供宿主对完整文本显式调用。按照测试优先流程，Task 4 先记录 focused target 因 `expression_recommendation_engine.h` 不存在而无法编译的 RED 失败；实现后使用以下独立 CMake 开关验证：

```powershell
cmake -S . -B build-expression-recommendation -G Ninja -DNIAN_BUILD_TESTS=OFF -DNIAN_BUILD_EXPRESSION_RECOMMENDATION_TESTS=ON
cmake --build build-expression-recommendation --target nian_expression_recommendation_tests
ctest --test-dir build-expression-recommendation -R expression-recommendation-unit --output-on-failure
```

`NIAN_BUILD_EXPRESSION_RECOMMENDATION_TESTS` 默认 `OFF`。它保留 `target_link_libraries(... nian_core)`，强制启用断言，并为 MSVC 显式使用 UTF-8；CTest 工作目录固定为源码根目录，以读取 `tests/unit/data/expression_recommendation/scenario.json` 与 `data/expression/emotion.json`。不要将该定向测试迁入或用来规避 `tests/CMakeLists.txt`。完整遗留测试配置仍须单独执行 `cmake --fresh -S . -B build-existing-unit-baseline -G Ninja -DNIAN_BUILD_TESTS=ON`，并如实保留 `unit/test_expression.cpp` 缺失的 CMake 失败；`tests/CMakeLists.txt` 中的 `unit/test_composite_language_model.cpp` 条目也必须保持可见，不能删除、隐藏或新增无关 stub。2026-07-31 的 Phase 6 结果为 focused CTest 1/1 通过。

Task 3 的映射契约：根对象必须为 `version: 1` 和 `mappings` 数组；每个 `(scenario, emotion)` 必须唯一且非空，表达项必须有非空 value、`emoji` 或 `kaomoji` 类型、有限 `[0,1]` score 以及可选的 `[1,3]` 强度边界。唯一 pair 使用结构化 `(std::string, std::string)` 键，而非控制字符分隔；加载通过临时对象完成，失败不会覆盖已加载的有效图；查询没有 emotion-only fallback。定向测试通过真实文件加载的表驱动 fixture 覆盖严格拒绝路径，以及 JSON 顺序、默认与包含性强度边界、失败重载字段保持、控制字符 pair 和候选的情绪/基础分 Clamp。受审生产数据仅为 `data/expression/scenario.json` 和 `data/expression/expression_map.json`，不得修改 `data/expression/emoji.dict` 或 `data/expression/kaomoji.dict`。

## Expression Recommendation Engine 与导入审计边界（Phase 1–6 已完成）

已确认的 Expression Recommendation 第一阶段只允许宿主在取得完整文本后显式调用；不得接入实时拼音 `CandidatePipeline`，也不得修改 Analyzer 主流程、Decoder、DAG/Viterbi、`ExpressionProvider` / `ExpressionRanker` 的公开 API、UserDictionary Storage、`.ndict` 或 `nian.nrgm`。实现必须从 `ExpressionContextAnalyzer`、`ScenarioDetector`、`ExpressionKnowledgeBase` 和候选生成器开始，最后复用 `ExpressionRanker -> FeatureExtractor -> UnifiedRanker`，不得增加第二套最终评分公式。

数据加载必须使用 `LoadDataDirectory()`；它以临时 `ScenarioDetector`、`ExpressionContextAnalyzer` 和 `ExpressionKnowledgeBase` 加载 version 1 的 `scenario.json`、`emotion.json`、`expression_map.json`，其中知识图只能包含精确 `(scenario, emotion)` 映射、受限类型、`[0,1]` 基础分和 `[1,3]` 强度范围。任何失败必须在错误中包含文件名且保留上一份完整有效状态。未来宿主接入只能按以下顺序：`LoadDataDirectory("data/expression")` 一次、`SetRanker(&existing_expression_ranker)`、`Recommend(full_text)`；不得从实时拼音链路调用。成功调用 `Recommend()` 仅可走 `ExpressionRanker -> FeatureExtractor -> UnifiedRanker`；不要在 engine、宿主或 Provider 新增评分公式。focused 测试还必须保留 success、complaint/thanks、`人工智能发展` / `python开发` / `机器学习模型` 无结果、历史提升与失败重载用例。

新增规则须默认保守：`ScenarioDetector` 仅在分数达到规则阈值时返回场景，任何负关键词直接抑制规则；`ExpressionContextAnalyzer` 可以为直接调用者保留无场景的已识别情绪与强度。只有 `ExpressionRecommendationEngine` 负责要求非空场景、非空情绪和正强度后再生成候选；`人工智能发展`、`python开发`、`机器学习模型` 仍必须作为引擎层无误触发回归样例。失败重载必须有三个各含 `scenario.json`、`emotion.json`、`expression_map.json` 的区分性目录，分别令其中一个文件失败；断言每个错误提及该文件，并使用能暴露后来失败前场景替换的探针，逐项比较重载前后的完整结果列表（text、expression、emotion、type、score、intensity、user_preference、顺序）。

Task 5 外部颜文字导入只能使用 `tools/expression_builder/import_expression_sources.py`，并以 `python -m pytest tools/expression_builder/tests/test_import_expression_sources.py -q --basetemp=build\pytest-expression-audit -p no:cacheprovider` 验证。该程序只能读取五个固定外部源基名（`custom_phrase_dict_data.txt`、`Temreg_dict_data.txt`、`lmeee_dict_data.txt`、`sougou_dict_data.txt`、`A_kaomoji_dict_data.txt`）及显式传入的当前 `kaomoji.dict`；不得调用、导入或修改 `kaomoji_source.py`，不得写源目录、`data/expression`、`.ndict`、`kaomoji.dict`、`emoji.dict` 或 CMake 测试定义。输出目录只能由它创建 `expression_import_report.json` 与 `expression_review.json` 两个确定性 JSON；实际审计生成物放在已忽略的 `build/expression-import-audit`，不得加入 Git。2026-07-31 的实际审计计数为 raw/parseable 2,120、unique 1,405、production overlap 21、new 1,384、conflicts 715、missing trigger 5。Phase 6 的该工具 pytest 为 2/2 通过。实现与测试规范见 `docs/superpowers/specs/2026-07-30-expression-recommendation-engine-design.md`。
