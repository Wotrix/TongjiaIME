# NianIME 架构

## 层次

```
各平台适配层（TSF / Cocoa / Android / iOS）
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
  -> CandidateRanker（合并: freq + path + 0.4 * lm_score）
  -> 最终排序候选
```

## 语言模型（v0.2 新增）

.ngram v1 二进制格式，在线 mmap 加载，零拷贝查询。
训练通过离线 Python 流水线完成，不依赖运行时。

详见 `language_model.md`。

## 约束

- 核心层仅 C++17 + STL，禁止平台 API
- 零 UI、零系统 IO（接口注入）
- C ABI 对外接口
- 单向分层依赖

## Unified Ranking Layer（Feature 模型与评分核心）

`src/input/ranker/ranking_feature.*` 已提供 `RankingFeature`（Dictionary、User、Position、Language Model、Expression、Context 六项 `[0, 1]` 正向 Feature）和 `RankingConfig`（有限非负权重）的清洗模型。`src/input/ranker/unified_ranker.cpp` 已提供唯一的最终加权求和实现，构造时清洗配置，评分时清洗 Feature。

当前输入处理流程仍由 `CandidateRanker` 完成普通候选排序；`CandidateRanker` 与 `ExpressionRanker` 的既有 API 未改，Facade 迁移尚未完成。此增量没有修改 Decoder、DAG/Viterbi、`.ndict`、词库加载、UserDictionary Storage 或 ExpressionProvider。

`src/input/ranker/feature_extractor.*` 位于 Feature 与最终加权之间：它从 Candidate 或 Expression 上下文提取初始正向 `[0, 1]` Feature，并允许通过 `ICandidateFeatureProvider`、`IExpressionFeatureProvider` 和 `ILanguageModelFeatureProvider` 追加 Feature。所有 Provider 指针均为非拥有引用，调用方负责生命周期。未注入 Language Model Provider 时，Language Model 与 Context Feature 默认都为 `0`；该边界不加载 `nian.nrgm`，不执行真实模型 I/O。
