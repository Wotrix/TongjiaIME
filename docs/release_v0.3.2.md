# NianIME v0.3.2 Release Summary

## Overview

NianIME v0.3.2 introduces a production N-gram language model infrastructure
with offline training, validated C++ runtime integration, and CandidateRanker
improvement.

## Major Features

- Production dictionary runtime (core.ndict, tech.ndict)
- Binary dictionary format (.ndict v3)
- DAT Trie optimization
- StaticDictionary / CompositeDictionary
- DAG / Viterbi Decoder
- N-gram language model v1 (.ngram format)
- NgramBuilder offline pipeline (Python)
- pyngram standalone package (format compiler + runtime)
- C++ NgramLoader / NgramModel runtime (mmap, zero-copy)
- CandidateRanker language model integration
- Ranking weight validation (language_weight=0.4)

## Validation

| Layer | Tests | Result |
|-------|-------|--------|
| Python (builder + runtime) | 99/99 | PASS |
| C++ (cmake + ninja + ctest) | 1/1 | PASS |
| Ranking (CandidateRanker) | 5/6 expected | 0 wrong flips |

Model: core50k.ngram (79.7 MB, 194K vocab, PPL 363, OOV 0.93%)

## Resource Policy

Large model binaries are NOT committed to Git history. Distribution options:

- Git LFS for tracked binary files
- GitHub Release Assets for downloadable models
- Build pipeline scripts are version-controlled
- SHA256 provenance recorded for reproducibility

## What's Not Included

- general.ngram (full Wikipedia training) — postponed until real IME testing
  shows OOV rate > 5% or specific ranking improvement targets
- New LM architectures (Transformer, RNN) — not needed for current use case
- CompositeLanguageModel — not needed at this scale

## Build

```powershell
cmake -B build -GNinja -DNIAN_BUILD_NGRAM_RUNTIME_EVAL=ON
ninja -C build nian_ngram_runtime_eval
ctest --test-dir build -R ngram-runtime-eval
```

Requires: CMake 3.25+, C++17 compiler, Jieba 0.42.1, Python 3.14
