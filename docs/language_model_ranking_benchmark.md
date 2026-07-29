# CandidateRanker Ranking Benchmark Design

**Status:** Design document. Cannot execute without C++ build environment.

## Goal

Compare ranking with and without N-gram language model.

- Baseline: Dictionary frequency-only (RankingWeights.language=0.0)
- Enhanced: Frequency + N-gram score (RankingWeights.language=0.4)

## Metrics

- Top-1 / Top-3 / Top-5 accuracy
- Mean Reciprocal Rank (MRR)

## Test Categories

| Category | File | Description |
|----------|------|-------------|
| common | tests/language/common.txt | Everyday Chinese sentences |
| tech | tests/language/tech.txt | Technical domain text |
| ambiguous | tests/language/ambiguous.txt | Pinyin homophone pairs |
| context | tests/language/context.txt | Natural vs scrambled |

## Required Components

Full pipeline: CandidateGenerator, Decoder, CandidateRanker, NgramModel, cpp_runtime_eval

## Output JSON

```json
{
  "model": "core50k.ngram",
  "baseline_top1": 0.75,
  "ngram_top1": 0.85,
  "categories": {
    "ambiguous": { "baseline_top1": 0.6, "ngram_top1": 0.8 }
  }
}
```

## Limitation

Python-only benchmark (tools/ngram_benchmark/) measures PPL/OOV but cannot simulate ranking comparison.
Full benchmark requires C++ Runtime and CandidateRanker.
