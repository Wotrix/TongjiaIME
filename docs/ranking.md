# NianIME Ranking Architecture

## Current Architecture (v0.3.2)

The ranking pipeline sits at the end of the input processing chain:

```
User Input → Analyzer → CandidateGenerator → Decoder (DAG + Viterbi) → Ranker → Output
```

### CandidateRanker Compatibility Facade

`CandidateRanker` keeps its four constructors, two `rank` overloads, and two `score` overloads. It translates the legacy `RankingWeights` / `RankerConfig` fields into `FeatureExtractionConfig` and `RankingConfig`, extracts one normalized `RankingFeature`, and delegates final scoring to `UnifiedRanker` exactly once per candidate.

`CandidateScore` retains the legacy diagnostic field names for callers, but `total()` now returns its cached `final_score`; it does not add diagnostics locally. The Facade writes raw language-model Feature diagnostics to `Candidate::language_score`, writes `final_score` to `Candidate::score`, and keeps `std::stable_sort` so equal scores preserve Decoder order. Learning facts are obtained only through an injected `IUserDictionary::get_frequency`.

### RankerConfig

`RankerConfig` (alias for `RankingWeights`) provides fully tunable weights:

```cpp
struct RankerConfig {
    double frequency = 1.0;
    double path = 1.0;
    double length = 0.25;
    double user_frequency = 2.0;
    double max_user_frequency_bonus = 6.0;
    uint32_t min_user_frequency_for_bonus = 2;
    double language = 0.4;
};
```

All weights are exposed for experimentation without changing the ranker core.

## Unified Ranking Core (Incremental)

`src/input/ranker/ranking_feature.*` defines the normalized input model for the new ranking core:

- `RankingFeature` contains `dictionary_score`, `user_score`, `position_score`, `language_model_score`, `expression_score`, and `context_score`.
- Every Feature is positive and normalized to `[0, 1]`: non-finite and non-positive values become `0`, and values above `1` become `1`.
- `RankingConfig` supplies the matching six weights, all defaulting to `1.0`; non-finite and non-positive weights become `0`.

`UnifiedRanker` owns the sole final-score implementation:

```text
score = dictionary_score * dictionary_weight
      + user_score * user_weight
      + position_score * position_weight
      + language_model_score * language_model_weight
      + expression_score * expression_weight
      + context_score * context_weight
```

The constructor sanitizes the configuration and `score()` sanitizes the Feature. `src/input/ranker/feature_extractor.*` centralizes initial Candidate and Expression Feature extraction before the final weighted sum. It exposes `ICandidateFeatureProvider`, `IExpressionFeatureProvider`, and `ILanguageModelFeatureProvider` as non-owning Provider contracts; callers keep every Provider alive longer than its `FeatureExtractor`. Initial output is positive and normalized to `[0, 1]`. Without an injected LM Provider, both `language_model_score` and `context_score` default to `0`; this layer does not load `nian.nrgm` or perform real model I/O.

`CandidateRanker` now consumes this core as a compatibility Facade; it has no local final weighted formula. A private adapter preserves legacy `ILanguageModel` preference direction by converting finite non-positive log probabilities with `exp(log_probability)` into a `[0, 1]` Language Model Feature. With no legacy model, no Provider is supplied and the Feature is `0`.

`ExpressionRanker` also consumes the core as a compatibility Facade while preserving `SetHistory()` and `Rank()` unchanged. Per expression, it reads the optional `ExpressionHistory` preference, calls `FeatureExtractor::extract_expression()`, and obtains `RankedExpression::score` only from `UnifiedRanker::score()`. Its `{0.0, 2.0, 0.0, 0.0, 1.0, 0.0}` configuration keeps the existing positive effects of base score × intensity and capped history preference without a second local total formula. `std::stable_sort` preserves Provider order for equal final scores, and expression ranking has no effect on a normal `CandidateRanker` score. Decoder, Pipeline, DAG/Viterbi, dictionary loading, UserDictionary Storage, and ExpressionProvider remain unchanged; no `original_text` rule is introduced.

## Design Decisions

1. **Stable sort via `std::stable_sort`** — candidates with equal scores preserve decoder output order, ensuring deterministic results across runs
2. **Log-scaled frequency** — `log1p(frequency)` flattens the heavy tail of high-frequency words, preventing common words from dominating
3. **Position feature** — normalized decoder-path and segment signals share the legacy path/length weight, favoring complete words without a second final-score formula
4. **LM integration** — the private legacy adapter converts log probability to a positive bounded Feature while preserving preferred-versus-fallback order
5. **User dict cap** — normalized user preference is capped by the configured legacy maximum before UnifiedRanker applies its weight

## Benchmark Methodology

Two benchmark scripts run from `benchmarks/`:

- **`dict_benchmark.py`** — measures dictionary-level latency: mmap load, lookup, prefix, jianpin
- **`pipeline_benchmark.py`** — measures end-to-end candidate generation throughput

Benchmark data from v0.3.2 (343 MB ndict):

| Metric | Value |
|--------|-------|
| Dictionary load (mmap) | 122 ms |
| Lookup latency | 5-8 us/query |
| Prefix Top-10 latency | 9.8 us/query |
| Jianpin latency | 13.8 us/query |
| Pipeline throughput | 57,000 queries/sec |

## Test Coverage

| Test | Coverage |
|------|----------|
| `test_ranker.cpp` | Frequency ordering, complete word preference, stable sort, decoder integration |
| `ranker_v2_test.cpp` | RankerConfig defaults, custom weights, cached final score, ngram ranking, length penalty, config compatibility |
| `test_unified_ranker.cpp` | Feature/config sanitization, six-feature weighted sum, invalid-value handling, CandidateRanker behavior, ExpressionRanker history promotion, equal-score Provider-order stability, and expression-to-candidate score isolation |

## Future Directions

- Language model score calibration via holdout perplexity
- Context-length tuning (current window: 3 preceding words)
- Online weight optimization via user feedback
- LM/NLP model integration for semantic re-ranking
