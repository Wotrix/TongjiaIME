# NianIME Language Model Evaluation Report

## 1. Model Overview

core50k.ngram is a pilot language model trained on 50,000 Chinese Wikipedia pages.
It uses the .ngram v1 binary format with trigram MLE probabilities and
trigram-to-bigram-to-unigram-to-floor backoff.

**Status:** Experimental validation model. Not a production release.

## 2. Data Source

- Source: zhwiki-20260401-pages-articles-multistream.xml.bz2
- License: CC BY-SA 4.0 and GFDL
- Pages: 50,000
- Train sentences: 2,072,374
- Holdout sentences: 109,341
- Training tokens: 75,476,962
- Tokenizer: Jieba (HMM off) + NianIME core.dict (71 custom words)
- Deduplication: SQLite SHA256 dedup (1.0% duplicate rate)

## 3. Model Metrics

- Format: .ngram v1
- Size: 76 MB (budget 128 MB)
- Order: 3 (trigram)
- Vocabulary: 194,152 (cap 200K)
- Unigrams: 194,152
- Bigrams: 2,125,136
- Trigrams: 3,012,690
- CRC32: 0x41196ce4
- SHA256: ef037c3c6c0bb3a4b2dc7c4955d31e195afa5eb4ec4f1f2a81686a33b2a7b22e
- Thresholds: unigram 5, bigram 4, trigram 3

## 4. Evaluation

### Holdout Set (109,341 sentences)

| Metric | Value |
|--------|-------|
| Perplexity | 363.15 |
| OOV rate | 0.93% |
| Avg log prob | -5.89 |
| p50 PPL | 428.56 |
| p90 PPL | 5,054.50 |

### Benchmark Test Fixtures (Python-only)

| Category | PPL | OOV | Notes |
|----------|-----|-----|-------|
| common | 2,318 | 0.0% | 15 sentences, diverse vocab |
| tech | 6,170 | 3.7% | Tech terms OOV in Wikipedia corpus |
| ambiguous | 2,476 | 4.0% | Homophone pairs |
| context | 8,054 | 0.0% | Includes scrambled sentences |

Note: Small test set PPL is higher than full holdout (108K sentences, PPL 363).
Benchmark fixtures are smoke tests, not quality indicators.

## 5. Consistency

Python NgramModel.score() matches evaluate._NgramModel.score() exactly
for all tested sentences. Both implement the same backoff:
trigram -> bigram -> unigram -> floor(-20.0)

## 6. Unfinished

The following require a local C++ build environment and cannot be completed here:

- C++ mmap loading test
- NgramLoader CRC/offset validation
- Python vs C++ query consistency (unigram/bigram/trigram)
- CandidateRanker end-to-end ranking benchmark
- Real IME Top-K improvement test

See docs/cpp_runtime_validation_checklist.md for the exact commands to run.
