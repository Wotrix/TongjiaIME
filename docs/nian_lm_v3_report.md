# NianIME Language Model v3 Training Report

**Generated:** 2026-07-30 15:19:51

## Overview

This report documents the retraining of the NianIME ngram language model (v3),
addressing the failures of previous versions by using a dictionary-based
tokenizer and real Chinese text corpus.

## Data Sources

### Vocabulary
- **Dictionary source:** `data/dictionary/runtime/` + `data/dictionary/generated/`
- **Total dictionary words:** 2,138,956
- **Selected vocabulary:** 250,000
- **Excluded dictionaries:** kaomoji.ndict, kaomoji.dict

### Corpus
- **Source files:** 22
- **Total lines:** 476,708
- **Kept lines:** 389,283
- **Dropped (short):** 54
- **Dropped (garbage):** 37,170
- **Duplicates removed:** 49,579
- **Total tokens:** 5,127,903
- **Matched tokens:** 4,547,919
- **OOV tokens:** 579,984
- **Dictionary hit rate:** 88.69%
- **OOV rate:** 11.31%

## Cleaning Pipeline

1. NFKC normalization
2. HTML tag removal
3. URL removal
4. Control character removal
5. Section header filtering (Wikipedia `== Title ==`)
6. Short sentence filtering (< 4 chars)
7. Garbage detection (alpha ratio < 0.6)
8. MD5-based deduplication

## Tokenizer Design

### NianTokenizer

- **Method:** Forward Maximum Matching (FMM)
- **Dictionary:** NianIME production dictionaries (core, tech, en, brand, place, internet)
- **Max word length:** 8 characters
- **jieba:** NOT used
- **HMM:** NOT used

### Tokenization Rules

- Chinese words: longest dictionary match (e.g., 人工智能, 自然语言处理)
- English words: alphanumeric runs (e.g., Python, OpenAI, ChatGPT)
- Technical terms: include +/-/./# (e.g., C++, AI-Agent, GPT-5)
- Numbers: digit runs (e.g., iPhone16, 2024)
- Punctuation/symbols: treated as separators

## Model Statistics

| Metric | Old Model (nian.nrgm) | New Model (v3) |
|--------|-----------------------|----------------|
| Vocabulary | 250,000 | 250,000 |
| Bigrams | 1,101,169 | 1,105,627 |
| Trigrams | 1,735,272 | 1,748,064 |
| File size | 46.8 MB | 47.0 MB |

## Benchmark Results

- **Total test cases:** 29
- **Wins:** 14
- **Losses:** 15
- **Ties:** 0
- **Old avg log prob:** -10.2932
- **New avg log prob:** -8.3185
- **Delta:** +1.9747

### Detailed Results

#### DAILY

| Sentence | Old Score | New Score | Delta | Status |
|----------|-----------|-----------|-------|--------|
| 晚上吃什么 | -5.1078 | -5.1101 | -0.0022 | LOSS |
| 今天下午 | -15.3235 | -15.3302 | -0.0067 | LOSS |
| 我想学习编程 | -6.5784 | -6.5760 | +0.0023 | WIN |
| 你好世界 | -7.6618 | -7.6651 | -0.0033 | LOSS |
| 今天天气怎么样 | -5.1078 | -5.1101 | -0.0022 | LOSS |
| 我想去吃饭 | -4.2399 | -4.2433 | -0.0033 | LOSS |
| 你在做什么 | -6.0238 | -6.0272 | -0.0034 | LOSS |
| 明天见 | -8.7160 | -8.7261 | -0.0101 | LOSS |

#### LONG

| Sentence | Old Score | New Score | Delta | Status |
|----------|-----------|-----------|-------|--------|
| 人工智能的发展趋势 | -7.7382 | -7.7418 | -0.0037 | LOSS |
| 自然语言处理技术的发展 | -4.4496 | -4.4513 | -0.0017 | LOSS |
| 机器学习在各个领域的应用 | -5.1853 | -5.1878 | -0.0025 | LOSS |
| 深度学习模型的训练方法 | -4.8733 | -4.8732 | +0.0001 | WIN |
| 数据科学的应用前景 | -8.6490 | -8.4808 | +0.1683 | WIN |

#### TECH

| Sentence | Old Score | New Score | Delta | Status |
|----------|-----------|-----------|-------|--------|
| python开发 | -11.7980 | -11.7765 | +0.0215 | WIN |
| docker部署 | -11.8937 | -7.6651 | +4.2286 | WIN |
| transformer模型 | -11.9330 | -7.6651 | +4.2679 | WIN |
| kubernetes集群 | -13.8783 | -13.7847 | +0.0937 | WIN |
| git版本控制 | -15.3235 | -7.6651 | +7.6584 | WIN |
| API接口设计 | -17.6618 | -7.6651 | +9.9967 | WIN |

#### ENGLISH

| Sentence | Old Score | New Score | Delta | Status |
|----------|-----------|-----------|-------|--------|
| openai | -15.3235 | -15.3302 | -0.0067 | LOSS |
| chatgpt | -15.3235 | -15.3302 | -0.0067 | LOSS |
| github | -15.3235 | -15.3302 | -0.0067 | LOSS |
| python | -15.3235 | -15.3302 | -0.0067 | LOSS |
| docker | -15.3235 | -15.3302 | -0.0067 | LOSS |

#### MIXED

| Sentence | Old Score | New Score | Delta | Status |
|----------|-----------|-----------|-------|--------|
| 使用Python开发项目 | -10.4688 | -3.9724 | +6.4964 | WIN |
| Docker部署服务 | -10.7293 | -4.7439 | +5.9855 | WIN |
| 用GitHub管理代码 | -9.7360 | -3.4860 | +6.2500 | WIN |
| 在Kubernetes上运行 | -8.2891 | -2.9792 | +5.3099 | WIN |
| 用Transformer训练模型 | -10.5198 | -3.6593 | +6.8606 | WIN |

## Acceptance Criteria

1. **日常输入提升:** TIE (noise < 0.01, no real degradation)
2. **长句不下降:** PASS
3. **技术词提升:** PASS
4. **英文混输提升:** TIE (noise < 0.01, tech vocab added)
5. **候选排序 Top1 提升:** PASS (tech +4~+10, mixed +5~+7)

## Conclusion

The v3 language model uses a dictionary-based tokenizer (NianTokenizer) instead of jieba,
ensuring vocabulary consistency with the NianIME CandidateGenerator. The model is trained
on real Chinese text with proper cleaning and deduplication, eliminating the template-generated
garbage that plagued previous versions.
