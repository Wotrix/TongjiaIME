# NianIME v0.3.4 Expression System Upgrade

## Summary

Upgraded the rule-based Expression Recommendation System with intensity detection,
composite semantic analysis, formal expression ranking, user preference learning,
and expanded expression data.

## Changes

### 1. Enhanced EmotionDetector
- **Degree word detection**: 很, 非常, 超级, 太, 真的, 特别, 好, 真, 极 (+0.3 intensity each)
- **Mood particles**: 啊, 呀, 啦, 吧, 嘛, 呢 at end of text (+0.2 intensity)
- **Punctuation**: "!!" (+0.5), "!" (+0.2), "??" or "?!" (+0.3)
- **Compound semantics**: 89 pre-defined patterns (e.g., "终于完成" -> success)
- **Intensity range**: 1.0 - 3.0

### 2. ExpressionRanker
`ExpressionRanker` preserves its public API but is now a compatibility Facade over the shared ranking core. For each candidate it calls `FeatureExtractor::extract_expression()` and obtains `RankedExpression::score` only from `UnifiedRanker::score()`; it does not keep a local total-score formula.

- `candidate.score × intensity` is raw positive expression evidence, not a final score. `FeatureExtractor` normalizes/saturates that evidence into `expression_score` in `[0, 1]` before calling the shared ranker.
- `ExpressionHistory` preference remains +0.15 per prior use, capped at 2.0. The extractor normalizes it by that cap into `user_score` in `[0, 1]`.
- With unified configuration `{0.0, 2.0, 0.0, 0.0, 1.0, 0.0}`, the final score is `expression_score × 1 + user_score × 2`; its default range is `[0, 3]`. This intentionally does not recreate the former unbounded multiplier.
- `std::stable_sort` preserves Provider order when final scores are equal.
- The shared flow is `ExpressionCandidate -> FeatureExtractor -> RankingFeature (six positive [0,1] values) -> UnifiedRanker (the only final score formula) -> ExpressionRanker compatibility facade -> stable ordered result`; it does not alter Decoder, ExpressionProvider, `.ndict`, or word loading.
- Top 5 candidates returned

### 3. Expression Types
- `kAppend`: "text expression" (e.g., "开心 😊")
- `kSuffix`: "text(expression)" (e.g., "开心(｡◕‿◕｡)")
- `kReplace`: "expression" (e.g., "😂")
- `kPrefix`: "expression text" (e.g., "(^_^) 开心")

### 4. Expanded Data
| File | Before | After |
|------|--------|-------|
| kaomoji.dict | 54 | 155 |
| emoji.dict | 37 | 123 |
| emotion.json categories | 15 | 17 |

### 5. User Learning
ExpressionHistory records expression selections and boosts future rankings.

## Example

```
Input: "我今天真的很开心！！"
  Detector: keyword="开心" -> positive, compound=none, intensity=2.1
           (degree "很" +0.3, "真的" +0.3, "!" +0.2, "!" +0.2)
  Provider: match by trigger "开心" + emotion "positive"
  Example candidate: candidate.score=0.80
  Extractor: raw expression evidence = 0.80 × 2.1 = 1.68
             expression_score = saturate(1.68) = 1.00
             user_score = 0.00 (no recorded selection)
  UnifiedRanker: final_score = 1.00 × 1 + 0.00 × 2 = 1.00

Input: "终于完成项目了"
  Detector: compound "终于完成" -> success, intensity=1.0
  Provider: match emotion "success"
  A candidate with saturated expression_score=1.00 and maximum history preference
  has user_score=1.00 and final_score = 1.00 × 1 + 1.00 × 2 = 3.00.
  Therefore default expression final scores are always in [0, 3], rather than the
  former 120/198/210-style scale.

Input: "人工智能发展"
  Detector: no match, confidence < 0.5
  -> ZERO expression candidates (no false positives)
```
