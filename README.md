# NianIME

> **English** · [简体中文](README.zh-CN.md)

Cross-platform AI input method engine with N-gram language model support,
built on C++17 with zero platform dependencies. Current version: **v0.2**.

## Documentation

| Document | Description |
|----------|-------------|
| [ARCHITECTURE.md](docs/ARCHITECTURE.md) | System architecture (Chinese) |
| [language_model.md](docs/language_model.md) | N-gram language model (Chinese) |
| [DEVELOPMENT.md](docs/DEVELOPMENT.md) | Development guide (Chinese) |
| [CHANGELOG.md](docs/CHANGELOG.md) | Changelog (Chinese) |
| [ROADMAP.md](docs/ROADMAP.md) | Roadmap (Chinese) |

## Key Features

- Binary dictionary format (.ndict) with DAT Trie, 2M+ entries, mmap loading
- N-gram language model (.ngram v1), mmap zero-copy runtime
- DAG / Viterbi decoder for pinyin input
- CandidateRanker with language model integration (weight = 0.4)
- Wikipedia corpus pipeline for LM training
- pyngram: standalone Python .ngram toolkit

## Build

```powershell
cmake -B build -GNinja -DNIAN_BUILD_NGRAM_RUNTIME_EVAL=ON
ninja -C build nian_ngram_runtime_eval
ctest --test-dir build -R ngram-runtime-eval
```

Python tests:
```powershell
python -m pytest tools/ngram_builder/tests pyngram/tests -q
```

## Status

- Python: 75 passed, 24 skipped
- C++: 1/1 ctest passed
- LM: core.ngram (76 MB, 194K vocab, PPL 363, OOV 0.93%)
- Ranking: 5/6 expected, 0 wrong flips, language_weight = 0.4

## Principles

1. C++17 + STL only, no platform-specific APIs
2. Zero UI, zero system IO (injection + callback)
3. C ABI external interface (extern "C" + opaque handle)
4. Layered dependencies, offline .ngram training, online mmap loading
5. Large model files excluded from Git history
