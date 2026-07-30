# NianIME Accuracy Evaluation Report

- **Date**: 2026-07-30 13:09:07
- **Duration**: 3.65s
- **Model**: `nian.nrgm`
- **Dictionary**: `core.ndict`
- **Vocabulary Size**: 137216

## Summary Metrics

| Category | Cases | Top-1 | Top-5 | MRR | Avg Pos | Failures |
|----------|-------|-------|-------|-----|---------|----------|
| Overall | 137 | 94.2% | 98.5% | 0.9669 | 1.14 | 8 |
| Common | 20 | 100.0% | 100.0% | 1.0000 | 1.00 | 0 |
| High Freq | 19 | 100.0% | 100.0% | 1.0000 | 1.00 | 0 |
| Tech | 25 | 92.0% | 100.0% | 0.9533 | 1.12 | 2 |
| Name Place | 13 | 100.0% | 100.0% | 1.0000 | 1.00 | 0 |
| Mixed | 9 | 100.0% | 100.0% | 1.0000 | 1.00 | 0 |

## Overall

- **Test Cases**: 137
- **Top-1 Accuracy**: 94.2% (129/137)
- **Top-5 Accuracy**: 98.5% (135/137)
- **MRR**: 0.9669
- **Average Candidate Position**: 1.14

### Failure Cases

- `biancheng` -> expected `编程` (rank 2)
  - Top candidates: 变成 | 编程 | 编成 | 边城 | 便成

- `huwei` -> expected `华为` (not found)
  - Top candidates: 护卫 | 互为 | 虎威 | 湖尾 | 虎尾

- `shehuisiwang` -> expected `社会性死亡` (not found)

- `zhineng` -> expected `智能` (rank 3)
  - Top candidates: 只能 | 职能 | 智能 | 知能 | 之能

- `zhineng` -> expected `智能` (rank 3)
  - Top candidates: 只能 | 职能 | 智能 | 職能 | 知能

- `zhineng` -> expected `智能` (rank 3)
  - Top candidates: 只能 | 职能 | 智能 | 職能 | 知能

- `biancheng` -> expected `编程` (rank 2)
  - Top candidates: 变成 | 编程 | 编成 | 边城 | 辩称

- `biancheng` -> expected `编程` (rank 2)
  - Top candidates: 变成 | 编程 | 编成 | 边城 | 辩称

## Common

- **Test Cases**: 20
- **Top-1 Accuracy**: 100.0% (20/20)
- **Top-5 Accuracy**: 100.0% (20/20)
- **MRR**: 1.0000
- **Average Candidate Position**: 1.00

## High Freq

- **Test Cases**: 19
- **Top-1 Accuracy**: 100.0% (19/19)
- **Top-5 Accuracy**: 100.0% (19/19)
- **MRR**: 1.0000
- **Average Candidate Position**: 1.00

## Tech

- **Test Cases**: 25
- **Top-1 Accuracy**: 92.0% (23/25)
- **Top-5 Accuracy**: 100.0% (25/25)
- **MRR**: 0.9533
- **Average Candidate Position**: 1.12

### Failure Cases

- `biancheng` -> expected `编程` (rank 2)
  - Top candidates: 变成 | 编程 | 编成 | 边城 | 便成

- `zhineng` -> expected `智能` (rank 3)
  - Top candidates: 只能 | 职能 | 智能 | 知能 | 之能

## Name Place

- **Test Cases**: 13
- **Top-1 Accuracy**: 100.0% (13/13)
- **Top-5 Accuracy**: 100.0% (13/13)
- **MRR**: 1.0000
- **Average Candidate Position**: 1.00

## Mixed

- **Test Cases**: 9
- **Top-1 Accuracy**: 100.0% (9/9)
- **Top-5 Accuracy**: 100.0% (9/9)
- **MRR**: 1.0000
- **Average Candidate Position**: 1.00

## Analysis

- **Overall Top-1 Accuracy**: 94.2%
- **Overall Top-5 Accuracy**: 98.5%
- **Overall MRR**: 0.9669
- **Total failures**: 8 / 137

The dictionary quality is strong - most pinyin queries return the expected word as the top candidate via frequency-based ranking.
## Focused C++ Regression Verification

- **Date**: 2026-07-30
- **Target**: `NIAN_BUILD_EXPRESSION_RECOMMENDATION_TESTS=ON` / `expression-recommendation-unit`
- **Result**: 1/1 CTest passed; direct executable 33/33 OK.
- **Scope**: `ExpressionRecommendationEngine` has compile-time assertions for deleted copy/move construction and assignment. Three distinct failed-reload directories separately reject `scenario.json`, `emotion.json`, and `expression_map.json`; each error identifies its failing filename and an observable scenario-replacement probe confirms the complete `RankedExpression` list (expression, emotion, type, score, intensity, order) is unchanged.
- **Boundary**: No changes to the realtime `CandidatePipeline`, decoder, ranking API, dictionary storage, `.ndict`, or `nian.nrgm`.