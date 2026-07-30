# NianIME

> **English** · [简体中文](README.md)

Cross-platform AI input method engine with N-gram language model.
Built on C++17 with zero platform dependencies. Version: **v0.2**.

## Documentation

| Document | Description |
|----------|-------------|
| [ARCHITECTURE.md](docs/ARCHITECTURE.md) | Architecture (Chinese) |
| [DEVELOPMENT.md](docs/DEVELOPMENT.md) | Development guide (Chinese) |
| [language_model.md](docs/language_model.md) | Language model (Chinese) |
| [CHANGELOG.md](docs/CHANGELOG.md) | Changelog (Chinese) |
| [ROADMAP.md](docs/ROADMAP.md) | Roadmap (Chinese) |

## Features

- .ndict binary dictionary, DAT Trie, 2M+ entries, mmap
- .ngram v1 language model, mmap zero-copy
- DAG / Viterbi pinyin decoder
- CandidateRanker + LM (weight=0.4)
- Wikipedia corpus pipeline
- pyngram Python toolkit
- Storage-injected user dictionary: `IUserDictionaryStorage`, `MemoryStorage`, and TSV `FileStorage`

## Status

- Python: 75 passed, 24 skipped
- C++: 1/1 ctest passed
- LM: core.ngram (76 MB, 194K vocab, PPL 363, OOV 0.93%)
- Ranking: 5/6 expected, 0 wrong flips

## Build

```powershell
cmake -B build -GNinja -DNIAN_BUILD_NGRAM_RUNTIME_EVAL=ON
ninja -C build nian_ngram_runtime_eval
ctest --test-dir build -R ngram-runtime-eval
```
