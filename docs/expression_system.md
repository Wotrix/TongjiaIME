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
```
score = base_score * intensity + user_preference
```
- Intensity multiplier from EmotionDetector
- User preference from ExpressionHistory (+0.15 per prior use, cap 2.0)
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
  Ranker: score = base * 2.1 intensity
  Candidates:
    我今天真的很开心(｡◕‿◕｡)  score=210
    我今天真的很开心 😊        score=210
    我今天真的很开心(^_^)      score=198

Input: "终于完成项目了"
  Detector: compound "终于完成" -> success, intensity=1.0
  Provider: match emotion "success"
  Candidates:
    终于完成项目了 🎉          score=120
    终于完成项目了(≧▽≦)       score=120

Input: "人工智能发展"
  Detector: no match, confidence < 0.5
  -> ZERO expression candidates (no false positives)
```
