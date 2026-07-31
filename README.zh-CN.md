# NianIME

> **English** · [简体中文](README.md)

Cross-platform AI input method engine with N-gram language model.
Built on C++17 with zero platform dependencies. Version: **v0.2.4**.

## Documentation

| Document | Description |
|----------|-------------|
| [ARCHITECTURE.md](docs/ARCHITECTURE.md) | Architecture (Chinese) |
| [DEVELOPMENT.md](docs/DEVELOPMENT.md) | Development guide (Chinese) |
| [language_model.md](docs/language_model.md) | Language model (Chinese) |
| [ranking.md](docs/ranking.md) | Unified ranking architecture (Chinese) |
| [CHANGELOG.md](docs/CHANGELOG.md) | Changelog (Chinese) |
| [release_v0.2.4.md](docs/release_v0.2.4.md) | v0.2.4 release notes (Chinese) |
| [ROADMAP.md](docs/ROADMAP.md) | Roadmap (Chinese) |

## Features

- .ndict binary dictionary, DAT Trie, 2M+ entries, mmap
- .ngram v1 language model, mmap zero-copy, deployed locally as `data/language/nian.nrgm`
- DAG / Viterbi pinyin decoder
- Unified Ranking Layer with six positive `[0,1]` features and one final-score implementation
- CandidateRanker and ExpressionRanker compatibility facades
- Wikipedia corpus pipeline
- pyngram Python toolkit
- Storage-injected user dictionary: `IUserDictionaryStorage`, `MemoryStorage`, and TSV `FileStorage`

## Status

- Python (2026-07-30): 74 passed, 25 skipped
- C++ ngram runtime eval: 1/1 ctest passed
- Targeted merged C++ verification: 13 Unified Ranking + 4 UserDictionary Storage checks passed
- Full `nian_tests` CMake target is currently blocked by pre-existing missing test sources; the entries are retained and documented in `docs/DEVELOPMENT.md`
- LM: `data/language/nian.nrgm` is the local deployment resource. Production `.nrgm` binaries are not committed to Git; the provider boundary exists but is not injected into the ranking layer yet

## Build

```powershell
cmake -B build -GNinja -DNIAN_BUILD_NGRAM_RUNTIME_EVAL=ON
ninja -C build nian_ngram_runtime_eval
ctest --test-dir build -R ngram-runtime-eval
```
