# NianIME v0.2.4 发布说明

**发布日期：2026-07-31**

## 版本概述

v0.2.4 在 v0.2 的词典与语言模型运行时基础上，完成统一排序层、跨平台用户词典存储抽象、整句表达推荐引擎及 Windows x64 核心测试基线恢复。该版本仍是纯 C++17 核心引擎发布，不包含 Windows TSF 等平台宿主实现。

## 核心更新

### 统一排序层

- 新增 `RankingFeature`、`RankingConfig`、`FeatureExtractor` 与 `UnifiedRanker`，集中处理候选和表达式的正向特征提取与唯一最终评分。
- `CandidateRanker`、`ExpressionRanker` 保持兼容 Facade 和稳定排序行为；现有 Decoder、DAG/Viterbi、词典加载路径均未改变。

### 用户词典存储

- 引入 `IUserDictionaryStorage`，提供内存与 TSV 文件存储实现。
- 保持 `UserDictionary(path)` 的既有兼容入口，并为 Android/iOS 等宿主保留注入式存储适配边界。

### 整句表达推荐

- 增加严格 JSON 读取、保守场景检测、上下文分析、表达知识库、候选生成及宿主显式调用的 `ExpressionRecommendationEngine`。
- 推荐不会接入实时拼音 `CandidatePipeline`；最终表达排序仍复用 `ExpressionRanker -> FeatureExtractor -> UnifiedRanker`。
- 新增只读颜文字来源审计工具，仅生成审核报告，不会自动改写生产词库或表达数据。

### 制品分发

- `data/dictionary/runtime/core.ndict` 改为本地或 Release 制品，不进入 Git 历史。
- `data/language/nian.nrgm` 与 `models/production/*.nrgm` 同样不进入 Git 源码快照，按本地部署或制品渠道提供。

## 验证结果

| 项目 | 结果 |
|------|------|
| Windows x64 `nian_tests.exe` | 正常退出，`Total: 200` |
| Windows x64 CTest | 2/2 passed（`nian_unit_tests`、`ngram-runtime-eval`） |
| Python 测试 | 74 passed，25 skipped |
| 表达推荐定向 CTest | 1/1 passed |
| 颜文字导入审计 pytest | 2/2 passed |

## 发布范围与限制

- 本 Release 仅提供源码快照，不附带大体积词库或语言模型二进制。
- 本 Release 不代表 Windows TSF COM/Text Service 平台适配已完成；当前仓库不含相关实现。

## 构建

```powershell
cmake -S . -B build -G Ninja -DNIAN_BUILD_TESTS=ON -DNIAN_BUILD_NGRAM_RUNTIME_EVAL=ON
cmake --build build --target nian_tests nian_ngram_runtime_eval --parallel 4
ctest --test-dir build --output-on-failure
```
