# NianIME 语言模型

.ngram v1 格式的稀疏三元语言模型，支持 mmap 零拷贝运行时加载。

## 架构

```
Wikipedia dump
  -> prepare_wiki_corpus.py（清洗、分词、去重、分区）
  -> build_ngram.py（计数、MLE 概率、编译 .ngram）
  -> .ngram 二进制文件
  -> C++ NgramLoader：mmap -> 查询 unigram/bigram/trigram
  -> CandidateRanker compatibility Facade：legacy ILanguageModel -> [0, 1] Feature -> UnifiedRanker
```

## 格式

| 区块 | 内容 |
|------|------|
| Header | magic, version, order, offset/count, CRC32 |
| Vocabulary | word_id -> UTF-8 词 |
| Unigrams | word_id, float32 对数概率 |
| Bigrams | prev_word_id, word_id, 对数概率 |
| Trigrams | first_id, second_id, word_id, 对数概率 |

所有 section 8 字节对齐，记录定长，直接 mmap。

## 回退顺序（匹配 C++ NgramModel::score）

trigram -> bigram -> unigram -> floor(-20.0)，OOV 词也返回地板值。

## 当前模型：nian.nrgm

- 训练数据：50K Wikipedia 页（75M token）
- 大小：76 MB，词汇：194K，PPL：363，OOV：0.93%
- 编译：确定性（同一输入产生同一 SHA256 输出）
- 阈值：unigram 5 / bigram 4 / trigram 3

## 排序验证

- language_weight = 0.4（推荐默认值）
- 5/6 预期行为确认，0 错误翻转
- LM 能在上下文明确时提升正确候选（cs2：算法 f95 -> Top1）
- LM 保持高频稳定性（neg1：好 f200 不被替换）

## Unified Ranking Feature Provider 边界

`FeatureExtractor` 可选择性接收非拥有的 `ILanguageModelFeatureProvider`，由调用方保证 Provider 生命周期。`CandidateRanker` 对旧 `ILanguageModel` 使用私有适配器：将有限且非正的对数概率转换为 `exp(log_probability)`，得到正向 `[0, 1]` Feature，因此保留偏好候选高于回退候选的方向。未注入旧模型时不创建 Provider，Language Model Feature（以及默认 Context Feature）均为 `0`；即使语言模型权重非零，也不会改变没有模型时的排序。本层不加载 `nian.nrgm`，也不执行真实模型 I/O。

## 训练流程

```powershell
python tools/ngram_builder/prepare_wiki_corpus.py --input <dump.bz2> --output-dir <corpus> --sha256 <SHA>
python tools/ngram_builder/build_ngram.py --input <corpus> --output <model.ngram> --order 3 --min-unigram 5 --min-bigram 4 --min-trigram 3 --max-vocab 200000
python tools/ngram_builder/evaluate.py --model <model.ngram> --holdout <corpus/holdout.txt>
```

## 工具

| 工具 | 语言 | 用途 |
|------|------|------|
| pyngram/format.py | Python | .ngram 编 / 译器 |
| pyngram/runtime.py | Python | 运行时查询 API |
| build_ngram.py | Python | 训练流水线 CLI |
| evaluate.py | Python | 困惑度 / OOV 评估 |
| nian_ngram_runtime_eval | C++ | 加载 + 排序验证 |
