# NianIME v0.2 发布说明

## 版本概述

本版本完成生产级词典 Runtime 与 N-gram 语言模型排序基础设施。

## 核心更新

- .ndict 二进制词典格式 + DAT Trie Runtime
- 多词典加载（core.ndict / tech.ndict）
- DAG / Viterbi 解码器
- N-gram v1 语言模型（.ngram 格式）
- pyngram 独立包：编译、校验、运行时查询
- 中文 Wikipedia 语料处理流水线
- CandidateRanker 语言模型评分集成（language_weight = 0.4）

## 验证结果

| 项目 | 结果 |
|------|------|
| Python 测试 | 75 passed (24 skipped) |
| C++ ctest | 1/1 passed |
| 语言模型 | core.ngram（76 MB, 194K 词汇, PPL 363, OOV 0.93%） |
| 排序验证 | 5/6 预期行为，0 错误翻转 |

## 资源策略

大型模型资源不提交 Git 历史。后续通过 Git LFS 或 GitHub Release Assets 管理。

## 构建

```powershell
cmake -B build -GNinja -DNIAN_BUILD_NGRAM_RUNTIME_EVAL=ON
ninja -C build nian_ngram_runtime_eval
ctest --test-dir build -R ngram-runtime-eval
```
