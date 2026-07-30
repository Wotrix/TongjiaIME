# NianIME Ranking Architecture

## Current Unified Ranking Architecture

All ranking paths use one pipeline:

```text
Candidate or ExpressionCandidate
  -> FeatureExtractor
  -> RankingFeature (six positive [0,1] values)
  -> UnifiedRanker (the only final score formula)
  -> CandidateRanker or ExpressionRanker compatibility facade
  -> stable ordered result
```

`RankingFeature` contains `dictionary_score`, `user_score`, `position_score`,
`language_model_score`, `expression_score`, and `context_score`. Each value is
sanitized to a finite positive `[0, 1]` value (non-finite and non-positive input
becomes `0.0`). `RankingConfig` supplies the matching six finite non-negative
weights. `UnifiedRanker` in `src/input/ranker/unified_ranker.cpp` owns the only
final-score formula:

```text
score = dictionary_score * dictionary_weight
      + user_score * user_weight
      + position_score * position_weight
      + language_model_score * language_model_weight
      + expression_score * expression_weight
      + context_score * context_weight
```

No Facade, Provider, Decoder, or ExpressionProvider may add a second final-score
formula. Both compatibility Facades use `std::stable_sort`, so candidates with
equal final scores retain their Decoder or Provider order.

## Compatibility Facades

`CandidateRanker` preserves its four constructors, two `rank` overloads, and two
`score` overloads. It maps legacy configuration into feature extraction and
`RankingConfig`, reads learning facts only through injected
`IUserDictionary::get_frequency`, extracts one `RankingFeature`, and calls
`UnifiedRanker::score()` once per candidate. `CandidateScore::total()` returns
the cached `final_score`; legacy diagnostic fields remain available. A private
legacy `ILanguageModel` adapter preserves ordering by converting finite
non-positive log probabilities with `exp(log_probability)` into a bounded
Language Model Feature.

`ExpressionRanker` keeps `SetHistory()` and `Rank()` unchanged. For each
`ExpressionCandidate`, it passes expression evidence and optional history to
`FeatureExtractor::extract_expression()` and obtains `RankedExpression::score`
only from `UnifiedRanker::score()`. Its configuration
`{0.0, 2.0, 0.0, 0.0, 1.0, 0.0}` retains positive expression and history effects
without a local total formula. Expression ranking does not mutate normal
`CandidateRanker` scoring state.

## Future `nian.nrgm` Language-Model Boundary

1. `NrgmLanguageModelFeatureProvider` is runtime-owned and holds a loaded
   `nian.nrgm` runtime; `UnifiedRanker` performs no model I/O.
2. `score(LanguageContext, candidate_words)` queries raw model evidence and
   calibrates it to a finite positive `[0,1]` value.
3. A missing model, OOV-only evidence, or invalid numeric output returns `0.0`.
4. Inject the Provider non-owningly into `FeatureExtractor`; Decoder,
   ExpressionProvider, `.ndict`, word loading, `RankingFeature`, and
   `UnifiedRanker` do not change.
5. `RankingConfig::language_model_weight` alone enables, reduces, or disables
   LM influence. A future Context Provider follows the same pattern for
   `context_score` and `context_weight`.

The existing layer deliberately does not load `nian.nrgm`. Without an injected
Language Model Provider, `language_model_score` is `0.0`; the default
`context_score` is also `0.0`.

## Test Coverage

| Test source | Coverage |
|---|---|
| `test_unified_ranker.cpp` | Six-feature formula, weight-driven ordering, sanitization, LM Provider bounds, CandidateRanker Facade, and ExpressionRanker isolation |
| `ranker_v2_test.cpp` | Legacy configuration compatibility, cached final score, ngram ordering, and length behavior |
| `ranker_category_test.cpp` | Category compatibility with cached unified scores |

## Protected Boundaries

This migration does not modify Decoder, Pipeline, DAG/Viterbi, dictionary
loading, `.ndict`, UserDictionary Storage, or ExpressionProvider.
