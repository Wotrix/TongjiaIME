# NianIME（念输入法）

> [English](README.zh-CN.md) · **简体中文**

跨平台 AI 输入法核心引擎 + N-gram 语言模型，基于 C++17 构建，零平台依赖。当前版本 **v0.2.4**。

## 文档索引

| 文档 | 说明 |
|------|------|
| [CHANGELOG.md](docs/CHANGELOG.md) | 变更日志 |
| [ARCHITECTURE.md](docs/ARCHITECTURE.md) | 项目架构与输入处理流程 |
| [DEVELOPMENT.md](docs/DEVELOPMENT.md) | 开发指南与构建说明 |
| [language_model.md](docs/language_model.md) | N-gram 语言模型架构与训练 |
| [ranking.md](docs/ranking.md) | 候选排序与 Unified Ranking Layer 说明 |
| [Expression Recommendation 设计](docs/superpowers/specs/2026-07-30-expression-recommendation-engine-design.md) | 已确认、待实施的整句语义表达推荐设计 |
| [ROADMAP.md](docs/ROADMAP.md) | 路线图 |
| [release_v0.2.md](docs/release_v0.2.md) | v0.2 发布说明 |

## 当前状态

| 模块 | 说明 |
|------|------|
| 词库运行时 | .ndict + DAT Trie，200 万级词库，mmap 加载 |
| 解码器 | DAG + Viterbi Top-K |
| 候选排序 | `CandidateRanker` 与 `ExpressionRanker` 均为兼容 Facade：FeatureExtractor 提取 Feature，UnifiedRanker 计算最终分数，保留既有 API 与稳定排序 |
| 语言模型 | 本地部署资源为 `data/language/nian.nrgm`；生产 `.nrgm` 二进制不提交 Git，由 Release / 制品渠道提供；未来通过 Provider 接入统一排序层 |
| 训练流水线 | Wikipedia → pyngram → .ngram |
| 用户词典 | `IUserDictionaryStorage` 注入；内存与 TSV 文件存储 |
| Expression Recommendation | Task 1–3 已完成：严格 JSON、保守场景/Context、严格 `ExpressionKnowledgeBase` 与受审 `scenario.json` / `expression_map.json`，以及候选生成；尚未实现宿主引擎，也不进入实时拼音 CandidatePipeline |

## 验证

- Python 测试（2026-07-30）：74 passed, 25 skipped
- C++ ngram runtime ctest：1/1 passed
- 合并后定向 C++ 验证：Unified Ranking 13 项 + UserDictionary Storage 4 项通过
- `CompositeLanguageModel` 的完整公开头文件已恢复，`nian_core` 可在关闭测试的配置下构建；完整 `nian_tests` CMake 目标仍受既有缺失测试源文件阻塞，详见 [DEVELOPMENT.md](docs/DEVELOPMENT.md)，本次未删除、隐藏或替代这些条目
- 表达推荐定向 CTest（2026-07-30）：`expression-recommendation-unit` 为 1/1 通过；知识库部分以表驱动 fixture 经真实文件加载覆盖根/version/mappings、映射与表达对象、空值、重复 pair、分数及强度边界等严格拒绝路径，并覆盖 JSON 表达顺序、默认/包含性强度边界、失败重载字段保持和含 `\u001f` 的结构化 pair；候选部分覆盖格式化、去重、情绪写回及基础分 Clamp。目标关闭默认测试、单独链接 `nian_core`，不更改 `tests/CMakeLists.txt`，既有 `unit/test_expression.cpp` 缺失仍保持可见
- 语言模型：`data/language/nian.nrgm` 是本地部署资源；生产 `.nrgm` 二进制不进入 Git。Unified Ranking 尚未注入该模型，LM Feature 默认仍为 `0`

## 构建

```powershell
cmake -B build -GNinja -DNIAN_BUILD_NGRAM_RUNTIME_EVAL=ON
ninja -C build nian_ngram_runtime_eval
ctest --test-dir build -R ngram-runtime-eval
```

Python 测试：
```powershell
python -m pytest tools/ngram_builder/tests pyngram/tests -q
```

表达知识 JSON 定向测试：
```powershell
cmake -S . -B build-expression-recommendation -G Ninja -DNIAN_BUILD_TESTS=OFF -DNIAN_BUILD_EXPRESSION_RECOMMENDATION_TESTS=ON
cmake --build build-expression-recommendation --target nian_expression_recommendation_tests
ctest --test-dir build-expression-recommendation -R expression-recommendation-unit --output-on-failure
```

该独立目标默认关闭，验证 `src/input/expression/expression_json.*`、`ExpressionKnowledgeBase` 与 `ExpressionCandidateGenerator`；知识图只接受版本 1、非空精确 `(scenario, emotion)` 映射及受限 emoji/kaomoji 类型，唯一 pair 使用结构化键而非控制字符拼接，加载失败不会污染现有有效状态。生成器仅将 emoji 映射为 append、kaomoji 映射为 suffix 并 Clamp 基础分，仍由未来宿主经 `ExpressionRanker -> FeatureExtractor -> UnifiedRanker` 完成最终排序。它不替代完整 `nian_tests`，后者现有测试列表仍因缺少 `tests/unit/test_expression.cpp` 配置失败。

## Unified Ranking Layer（Feature 提取与唯一公式已实现）

统一流程：`Candidate or ExpressionCandidate -> FeatureExtractor -> RankingFeature（六项正向 `[0,1]`）-> UnifiedRanker（唯一最终公式）-> 兼容 Facade -> stable ordered result`。

- `RankingFeature` 提供 Dictionary、User、Position、Language Model、Expression、Context 六项 `[0, 1]` 正向 Feature；`RankingConfig` 的六项权重会清洗为有限非负值。
- `UnifiedRanker` 在 `src/input/ranker/unified_ranker.cpp` 持有唯一的最终加权求和公式，并在构造与评分时分别清洗配置和 Feature。
- `FeatureExtractor` 集中提取候选与表达式的初始正向 `[0, 1]` Feature；`ICandidateFeatureProvider`、`IExpressionFeatureProvider` 和 `ILanguageModelFeatureProvider` 的指针均为非拥有引用，调用方必须保持 Provider 生命周期。未注入 Language Model Provider 时，Language Model 和 Context Feature 默认均为 `0`。未来由 runtime-owned `NrgmLanguageModelFeatureProvider` 持有已加载的 `nian.nrgm` runtime，并以非拥有方式注入；缺模型、仅 OOV 证据或无效数值均返回 `0.0`，且只由 `RankingConfig::language_model_weight` 控制 LM 影响。
- `CandidateRanker` 已迁移为兼容 Facade：四个构造函数、两个 `rank` overload 和两个 `score` overload 保持不变；每次评分仅提取一次 `RankingFeature` 并调用一次 `UnifiedRanker`。`CandidateScore::total()` 读取缓存的 `final_score`，旧诊断字段继续保留。它只通过注入的 `IUserDictionary::get_frequency` 读取学习事实，保留 `std::stable_sort`。旧 `ILanguageModel` 在 Facade 内部适配为 `[0, 1]` Feature Provider（`exp(log_probability)`）；未注入模型时 LM Feature 为 `0`。`ExpressionRanker` 同样保持 `SetHistory()` / `Rank()` API：每个表达式调用 `extract_expression()` 与 `score()`，其 `{0.0, 2.0, 0.0, 0.0, 1.0, 0.0}` 配置保留基础分 × 强度及历史偏好的正向效果，并以 `std::stable_sort` 保留同分 Provider 顺序。普通 CandidateRanker 的评分状态不受表达式排序调用影响。未改变 Decoder、DAG/Viterbi、词库、UserDictionary Storage 或 ExpressionProvider。
