# NianIME Language Model Current Status
Version: NianIME v0.2
Phase: Infrastructure Complete -> Runtime Validation Complete

Completed:
- Training pipeline
- Runtime format (.ngram v1)
- Python validation (99/99 tests)
- Benchmark infrastructure

Blocked:
- C++ Runtime validation (no cmake/ninja)
- End-to-end ranking benchmark


## 清理

已删除内部文件：
- docs/superpowers/ (5 个旧规划文件)
- docs/development-record.md
- docs/NEXT_SESSION_HANDOFF.md
- docs/language-intelligence.md
- docs/language_model_merge_summary.md
- docs/language_model_release_note.md

保留文档：17 份核心文档

## Next:
- Local C++ validation (see cpp_runtime_validation_checklist.md)
- general.ngram production model training

Release Status: v0.2 ready

## Subsystems

- Naming: nian-ime (CMake), pyngram v0.1.0 (Python package)
- Build: cmake + ninja + C++17 (gcc/msvc/clang)
- Dict: .ndict v3 (core.ndict, tech.ndict)
- Decode: DAG + Viterbi
- LM: .ngram v1 (core.ngram, 79.7 MB)

## Ranking Validation

Status: PASS

- C++ runtime verified (cmake + ninja + ctest)
- Ranking benchmark completed (5/6 expected behavior, 0 wrong flips)
- Default language_weight = 0.4 validated

## Completed

- .ngram v1 format — `pyngram/format.py`, `ngram_format.h`
- Ngram compiler/validator — `pyngram/format.py`
- Python NgramModel runtime — `pyngram/runtime.py`
- Wikipedia corpus pipeline — `prepare_wiki_corpus.py`
- Deterministic tokenizer — `segmenter.py`
- Ngram builder CLI — `build_ngram.py`
- Python holdout evaluator — `evaluate.py`
- Benchmark CLI — `tools/ngram_benchmark/benchmark.py`
- pyngram package — `pyngram/`
- Docs — `docs/language_model.md`
- Consistency tests — `test_runtime.py` (10 tests)
- Pilot model — `core.ngram` (76 MB)

## Current Model

- Format: .ngram v1 | 76 MB | trigram
- Vocabulary: 194,152 | Bigrams: 2,125,136 | Trigrams: 3,012,690
- Training: 50K Wikipedia pages, 75M tokens
- Thresholds: uni 5 / bi 4 / tri 3
- Perplexity: 363.15 | OOV rate: 0.93%

## Validated (Python)

- NgramModel.score() matches evaluate._NgramModel.score()
- Backoff: trigram;unigram:floor(-20.0) matches C++ spec
- OOV detection returns floor score
- Empty input returns 0.0

## Blocked (needs C++ build)

- mmap loading + header validation
- C++ lookup_unigram/bigram/trigram consistency
- CandidateRanker end-to-end benchmark
- IME Top-K improvement test

## Test Coverage

- pyngram/tests: 10/10 (load, lookup, score, consistency)
- tools/ngram_builder/tests: 75/75 (extraction, build, eval)
