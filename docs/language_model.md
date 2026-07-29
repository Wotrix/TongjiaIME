# NianIME Language Model

NianIME uses a sparse trigram language model with MLE probabilities and
trigram-to-bigram-to-unigram-to-floor backoff, loaded via mmap with zero
copy at inference time.

## Architecture

```
┌─────────────┐     ┌──────────────┐     ┌─────────────┐
│ Corpus Prep │────→│ Ngram Builder│────→│ .ngram File │
│ (offline)   │     │ (offline)    │     │ (19 MB-76MB)│
└─────────────┘     └──────────────┘     └──────┬──────┘
                                                 │ mmap
                                          ┌──────▼──────┐
                                          │ NgramModel  │
                                          │ Load + Query│
                                          └──────┬──────┘
                                          ┌──────▼──────┐
                                          │ Ranker      │
                                          │ (language=0.4)│
                                          └─────────────┘
```

Two separate pipelines:
- **Offline** (Python): corpus → counting → MLE probabilities → .ngram binary
- **Online** (C++): mmap .ngram → query per decoder candidate → rank

### Backoff Strategy

For each target word with up to two words of context:

1. If context length >= 2, try trigram `P(word | w[i-2], w[i-1])`
2. If not found and context >= 1, try bigram `P(word | w[i-1])`
3. If not found, use unigram `P(word)`
4. If OOV (word not in vocabulary), return floor `-20.0`

### .ngram v1 Binary Format

| Section | Content |
|---------|---------|
| Header | magic, version, order, offsets, counts, CRC32 |
| Vocabulary | word_id (contiguous) → UTF-8 word blob |
| Unigrams | word_id, float32 log_probability |
| Bigrams | prev_word_id, word_id, float32 log_probability |
| Trigrams | first_word_id, second_word_id, word_id, float32 log_probability |

The file is structured for direct mmap: all sections are 8-byte aligned,
offsets are stored in the header, and every record is fixed-size.
CRC32 covers all content after the header.

## Data Sources

### Core Training Corpus

- Source: zhwiki-20260401-pages-articles-multistream.xml.bz2
- License: CC BY-SA 4.0 and GFDL
- Provenance: Wikimedia Foundation dumps (dumps.wikimedia.org)

### Current Model: core50k.ngram

| Metric | Value |
|--------|-------|
| Training pages | 50,000 (pilot) |
| Train sentences | 2,072,374 |
| Holdout sentences | 109,341 (~5%) |
| Training tokens | 75,476,962 |
| Thresholds | unigram 5 / bigram 4 / trigram 3 |
| Vocabulary | 194,152 (cap 200K) |
| Bigrams | 2,125,136 |
| Trigrams | 3,012,690 |
| Model size | 76 MB (budget 128 MB) |
| Perplexity | 363.15 |
| OOV rate | 0.93% |

### Probe Models (5K pages, for threshold selection)

| Probe | Thresholds | Vocab | Size | PPL | OOV |
|-------|-----------|-------|------|-----|-----|
| A | 5/3/2 | 200K | 21 MB | 351 | 2.0% |
| B | 5/4/3 | 200K | 12 MB | 534 | 2.0% |
| C | 8/5/4 | 160K | 8 MB | 684 | 2.9% |

Probe B thresholds chosen for 128 MB budget: 76 MB at 50K pages.

## Build Pipeline

All tools are in `tools/ngram_builder/`.

### 1. Extract Wikipedia Dump

```bash
python tools/ngram_builder/prepare_wiki_corpus.py \
    --input zhwiki-20260401-pages-articles-multistream.xml.bz2 \
    --output-dir corpus \
    --source-sha256 <SHA256> \
    --dictionary data/core.dict \
    --max-pages 50000
```

Output: `corpus/train.txt`, `corpus/holdout.txt`, `corpus/prepare.report.json`

### 2. Build N-gram Model

```bash
python tools/ngram_builder/build_ngram.py \
    --input corpus \
    --output model.ngram \
    --order 3 \
    --min-unigram-count 5 --min-bigram-count 4 --min-trigram-count 3 \
    --max-vocabulary 200000
```

Output: `model.ngram`, `model.ngram.report.json`

### 3. Evaluate

```bash
python tools/ngram_builder/evaluate.py \
    --model model.ngram \
    --holdout corpus/holdout.txt \
    --output eval.json
```

### 4. C++ Runtime Verification

```bash
cmake -B build -GNinja -DNIAN_BUILD_NGRAM_RUNTIME_EVAL=ON
ninja -C build nian_ngram_runtime_eval
ctest --test-dir build -R ngram-runtime-eval --output-on-failure
```

## Evaluation Method

Perplexity is computed as `exp(-avg_log_probability)` where
`avg_log_probability = sum(score(each_token)) / total_tokens`.

Each token's score follows the C++ backoff:
trigram → bigram → unigram → floor(-20.0).

Python `pyngram.runtime.NgramModel.score()` is verified to produce
identical results to `evaluate._NgramModel.score()`.

## Release Strategy

- 76 MB model is under 128 MB budget without Git LFS
- For full ~1.4M page training, file may exceed 200 MB
- Official release should use Git LFS or GitHub Releases
- Binary .ngram files are NOT committed to the repository without
  explicit LFS or Release-asset policy
- All build tools, tests, and documentation are version-controlled
- Training corpus and intermediate files stay out of Git history

## Key Files

| File | Purpose |
|------|---------|
| `pyngram/format.py` | .ngram compiler and validator |
| `pyngram/runtime.py` | Runtime model query (Python) |
| `tools/ngram_builder/build_ngram.py` | Build pipeline CLI |
| `tools/ngram_builder/evaluate.py` | Holdout evaluator CLI |
| `tools/ngram_builder/prepare_wiki_corpus.py` | Corpus preparation CLI |
| `tools/ngram_runtime_eval/main.cpp` | C++ runtime evaluator |
| `data/language/core50k.ngram` | Current pilot model |
| `data/language/core50k.benchmark.json` | Benchmark report |
| `docs/` | This and other documentation |

## Future Work

- Full Wikipedia training (~1.4M pages)
- Model pruning: quantize float32 log probabilities to float16
- Alternative smoothing (Kneser-Ney, modified Kneser-Ney)
- Dynamic vocabulary for domain-specific input
- Integration with NianIME `CandidateRanker` online ranking
- Benchmark pipeline with pinyin-to-candidate test sets
- C++ runtime ranking evaluation (requires local build)
