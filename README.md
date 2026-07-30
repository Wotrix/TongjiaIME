# NianIME（念输入法）

> [English](README.zh-CN.md) · **简体中文**

跨平台 AI 输入法核心引擎 + N-gram 语言模型，基于 C++17 构建，零平台依赖。当前版本 **v0.2.3**。

## 文档索引

| 文档 | 说明 |
|------|------|
| [CHANGELOG.md](docs/CHANGELOG.md) | 变更日志 |
| [ARCHITECTURE.md](docs/ARCHITECTURE.md) | 项目架构与输入处理流程 |
| [DEVELOPMENT.md](docs/DEVELOPMENT.md) | 开发指南与构建说明 |
| [language_model.md](docs/language_model.md) | N-gram 语言模型架构与训练 |
| [ROADMAP.md](docs/ROADMAP.md) | 路线图 |
| [release_v0.2.md](docs/release_v0.2.md) | v0.2 发布说明 |

## 当前状态

| 模块 | 说明 |
|------|------|
| 词库运行时 | .ndict + DAT Trie，200 万级词库，mmap 加载 |
| 解码器 | DAG + Viterbi Top-K |
| 候选排序 | CandidateRanker + 语言模型（weight=0.4）|
| 语言模型 | .nrgm v1，mmap 零拷贝，nian.nrgm（通用） + nian-domain.nrgm（领域） 76 MB |
| 训练流水线 | Wikipedia → pyngram → .ngram |

## 验证

- Python 测试: 75 passed, 24 skipped
- C++ ctest: 1/1 passed
- 语言模型: PPL 363, OOV 0.93%, 194K 词汇
- 排序验证: 5/6 预期行为, 0 错误翻转

## 构建

```powershell
cmake -B build -GNinja -DNIAN_BUILD_NGRAM_RUNTIME_EVAL=ON
ninja -C build nian_ngram_runtime_eval
ctest --test-dir build -R ngram-runtime-eval
```

Python 测试：
```powershell
python -m pytest tools/ngram_builder/tests pyngram/tests -q
```

## Unified Ranking Layer（设计审阅中）

- 已新增 [Unified Ranking Layer 设计说明](docs/superpowers/specs/2026-07-30-unified-ranking-layer-design.md)。
- 本文档记录的设计尚未改变当前运行时代码；当前普通候选仍通过 `CandidateRanker` 排序。
