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

## Unified Ranking Layer（设计审阅中）

当前运行时仍通过 `CandidateRanker` 完成普通候选排序。已确认的增量设计将在 `src/input/ranker/` 中增加 `RankingFeature`、`FeatureExtractor` 与 `UnifiedRanker`：两个既有 Ranker 将保留对外 API，并作为统一评分器的兼容 Facade。该设计不会改变 Decoder、DAG/Viterbi、`.ndict` 或词库加载流程；详见 `superpowers/specs/2026-07-30-unified-ranking-layer-design.md`。
