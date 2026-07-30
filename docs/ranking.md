# NianIME Ranking Architecture

## Current Architecture (v0.3.2)

The ranking pipeline sits at the end of the input processing chain:

```
User Input → Analyzer → CandidateGenerator → Decoder (DAG + Viterbi) → Ranker → Output
```

### Score Feature Model

Each candidate is scored via a `CandidateScore` that aggregates five independent features:

| Feature | Weight | Default | Description |
|---------|--------|---------|-------------|
| `frequency_score` | 1.0 | `log1p(frequency)` | Dictionary frequency bonus |
| `path_score` | 1.0 | Viterbi path score / segment_count | Decoder confidence |
| `length_bonus` | 0.25 | 1 / segment_count | Favor fewer segments |
| `user_frequency_bonus` | 2.0 | `log1p(user_freq)` | Learned user preference (capped at 6.0) |
| `language_model_score` | 0.4 | LM probability × context | N-gram context-aware scoring |

**Total**: `sum of all five weighted features`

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

## Design Decisions

1. **Stable sort via `std::stable_sort`** — candidates with equal scores preserve decoder output order, ensuring deterministic results across runs
2. **Log-scaled frequency** — `log1p(frequency)` flattens the heavy tail of high-frequency words, preventing common words from dominating
3. **Segment penalty** — path_score and length_bonus are divided by `segment_count`, favoring complete words over pinyin-split alternatives
4. **LM integration** — `LanguageModelManager::score()` evaluates preceding context via bi/trigram lookups
5. **User dict cap** — user_frequency_bonus is capped at 6.0 to prevent learned patterns from overriding core dictionary quality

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
| `ranker_v2_test.cpp` | RankerConfig defaults, custom weights, score component sum, ngram ranking, length penalty, config compatibility |

## Future Directions

- Language model score calibration via holdout perplexity
- Context-length tuning (current window: 3 preceding words)
- Online weight optimization via user feedback
- LM/NLP model integration for semantic re-ranking
