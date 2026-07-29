# NianIME（念输入法）

跨平台 AI 输入法核心引擎 + N-gram 语言模型，基于 C++17 构建，零平台依赖。当前版本 **v0.2**。

---

## 文档索引

| 文档 | 说明 |
|------|------|
| [ARCHITECTURE.md](docs/ARCHITECTURE.md) | 项目架构与输入处理流程 |
| [CHANGELOG.md](docs/CHANGELOG.md) | 变更日志（中文） |
| [DEVELOPMENT.md](docs/DEVELOPMENT.md) | 开发指南与构建说明 |
| [language_model.md](docs/language_model.md) | N-gram 语言模型架构与训练 |
| [ROADMAP.md](docs/ROADMAP.md) | 路线图 |
| [release_v0.2.md](docs/release_v0.2.md) | v0.2 发布说明 |
| [.codex/rules.md](.codex/rules.md) | 开发规则（Codex） |

## 当前状态

| 模块 | 路径 | 说明 |
|------|------|------|
| 拼音切分器 | `src/engine/` | 417 音节 + 贪心/DP 算法 |
| 词库运行时 | `.ndict` + DAT Trie | 200 万级词库，mmap 加载 |
| 解码器 | `src/input/decoder/` | DAG + Viterbi Top-K |
| 候选排序 | `src/input/ranker/` | CandidateRanker + 语言模型 |
| 语言模型 | `.ngram v1` | 二进制格式，mmap 零拷贝 |
| NgramBuilder | `tools/ngram_builder/` | Wikipedia → .ngram 流水线 |
| pyngram | `pyngram/` | 独立语言模型工具包 |
| C++ 评估器 | `tools/ngram_runtime_eval/` | NgramLoader 验证 |

### 验证

- Python 测试: 75 passed, 24 skipped
- C++ ctest: 1/1 passed
- 语言模型: core.ngram（76 MB, 194K 词汇, PPL 363, OOV 0.93%）
- 排序验证: 5/6 预期行为, 0 错误翻转, language_weight = 0.4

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

## 核心铁则

1. 核心层仅允许 C++17 + STL，禁止平台专属 API
2. 零 UI、零系统 IO：接口注入 + 回调提供
3. 对外接口遵循 C ABI：extern "C" + 不透明句柄
4. 单向分层依赖，语言模型 .ngram 格式，离线训练在线加载
5. 大型模型资源不提交 Git 历史

---

## English

Cross-platform AI input method engine with N-gram language model support, built on C++17 with zero platform dependencies. Current version: **v0.2**.

### Documentation

| Document | Description |
|----------|-------------|
| [ARCHITECTURE.md](docs/ARCHITECTURE.md) | System architecture (Chinese) |
| [language_model.md](docs/language_model.md) | N-gram language model design (Chinese) |
| [DEVELOPMENT.md](docs/DEVELOPMENT.md) | Development guide (Chinese) |

### Key Features

- Binary dictionary format (.ndict) with DAT Trie, 2M+ entries, mmap loading
- N-gram language model (.ngram v1), mmap zero-copy runtime
- DAG / Viterbi decoder for pinyin input
- CandidateRanker with language model integration (weight = 0.4)
- Wikipedia corpus pipeline for LM training
- pyngram: standalone Python .ngram toolkit

### Build

```powershell
cmake -B build -GNinja -DNIAN_BUILD_NGRAM_RUNTIME_EVAL=ON
ninja -C build nian_ngram_runtime_eval
ctest --test-dir build -R ngram-runtime-eval
```

### Test Status

- Python: 75 passed, 24 skipped
- C++: 1/1 ctest passed
- LM: core.ngram (76 MB, 194K vocab, PPL 363, OOV 0.93%)
