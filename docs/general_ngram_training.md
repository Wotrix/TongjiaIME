# general.ngram Production Training

## Purpose

general.ngram is the NianIME v0.4 default general-purpose language model.
It replaces core50k.ngram (pilot) with a production-scale model trained on
the full Chinese Wikipedia corpus.

## Pipeline

```
zhwiki-20260401-pages-articles-multistream.xml.bz2 (3.47 GB)
  |
  v
prepare_wiki_corpus.py
  --dictionary data/core.dict
  --max-pages 0 (all pages)
  |
  v
corpus/train.txt        (~2B tokens)
corpus/holdout.txt       (~5% holdout)
corpus/prepare.report.json
  |
  v
build_ngram.py
  --order 3
  --min-unigram-count 5
  --min-bigram-count 4
  --min-trigram-count 3
  --max-vocabulary 200000
  |
  v
general.ngram           (~200-300 MB)
general.ngram.report.json
  |
  v
evaluate.py + C++ runtime eval
  |
  v
validation report + release
```

## Parameters

| Parameter | Value | Rationale |
|-----------|-------|-----------|
| order | 3 | Trigram (validated on core50k) |
| min_unigram_count | 5 | Pilot A/B threshold |
| min_bigram_count | 4 | Pilot B threshold (balance size/quality) |
| min_trigram_count | 3 | Pilot B threshold |
| max_vocabulary | 200,000 | Covers 97%+ Wikipedia tokens |
| max_model_entries | 100,000,000 | ~5x core50k trigram count |
| max_count_entries | 100,000,000 | ~5x core50k raw count |

Estimated model size: 200-300 MB.

## Validation Gates

Before release, general.ngram MUST pass:

1. Python runtime validation (pyngram.runtime.NgramModel)
2. C++ runtime validation (cmake + ninja + ctest)
3. Ranking benchmark (CandidateRanker, language_weight=0.4)
4. Deterministic reproduction (same input -> same SHA256 output)
5. 128 MB or Git LFS policy decided

## Release

- Do NOT commit to plain Git history (200-300 MB binary)
- Use Git LFS or GitHub Releases for distribution
- Commit training parameters, evaluation report, and source manifest
- Keep corpus and intermediate files outside Git
