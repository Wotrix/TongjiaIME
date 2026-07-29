# general.ngram Production Training Plan

## Current: core50k.ngram (pilot)

76 MB pilot model on 50K Wikipedia pages. Validates pipeline, not production-scale.

## Production: general.ngram

- Source: Full zhwiki-20260401 (~1.4M pages, ~2B tokens)
- Pipeline: prepare -> build_ngram.py -> evaluate -> C++ validate -> release
- Threshold strategy: start with Probe B (5/4/3, 200K vocab), adjust by size/quality

## Parameter Adjustment Flow

| Parameter | Start | Adjust if |
|-----------|-------|-----------|
| min_unigram_count | 5 | OOV too high: decrease; model too large: increase |
| min_bigram_count | 4 | Model > 300 MB: increase |
| min_trigram_count | 3 | Model > 300 MB: increase |
| max_vocabulary | 200,000 | OOV too high: increase; model too large: decrease |
| max_model_entries | 50,000,000 | Trigram cap hit: increase |

Expected size: 200-300 MB (requires Git LFS)

## Prerequisites

1. Local C++ build (cmake, ninja)
2. CTest passing with core50k.ngram
3. Python/C++ score consistency verified
4. ~10 GB disk space for dump + corpus + model
5. Git LFS for tracking model binaries
