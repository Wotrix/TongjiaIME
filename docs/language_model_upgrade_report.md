# NianIME v0.3 Language Model Upgrade Report

## 1. Analysis (Phase 1)

### Root Cause of Poor IME Performance

The v0.2.8/v0.2.9 model was trained on a corpus where **64% of sentences (180K/281K) were garbage** — random words concatenated into strings and then re-segmented by jieba.

Example garbage output:
```
全国 丰富 实验 在 单 网络 作里 民族乡 会议 就 得 中国 广大 规模 抢英
```

The generation logic was:
```python
words = random.sample(word_pool, k)  # random words
raw = "".join(words)                  # concatenate
tokens = jieba.lcut(raw)             # re-segment → garbage
```

This produced hallucinated tokens ("作里", "抢英", "没天会") and taught the model fake bigram/trigram patterns.

### v0.2.7 (Wikipedia) vs v0.2.9 (Generated) Comparison

| Dimension | v0.2.7 Wikipedia | v0.2.9 Generated |
|-----------|-----------------|-----------------|
| Source | Real Wikipedia prose | Template + random words |
| Natural language % | 100% | ~36% |
| Vocabulary | 194K (real words) | 137K (mixed real + fake) |
| Bigram quality | Natural collocations | Random noise |

## 2. New Corpus Design (Phase 2)

### Architecture

Template-based natural sentence generation with domain-specific word pools:

| Category | Target | Actual | Quality |
|----------|--------|--------|---------|
| General Chinese (news/daily) | 300K | 159K | Natural sentences |
| IME input patterns | 125K | 35K | Short conversational |
| Tech enhancement | 75K | 73K | Domain terminology |
| Wordlist vocabulary | — | 349K | Single-word coverage |

Total: **625K sentences** (template + wordlist)

### Vocabulary Enhancement

Added jieba's full dictionary (349K words) as single-word-per-line corpus for unigram coverage.

## 3. Model Comparison

| Metric | nian.nrgm (Old) | nian-v2.nrgm (New) |
|--------|----------------|-------------------|
| Size | 55 MB | 7.7 MB |
| Vocabulary | 137,216 | 57,992 |
| Bigrams | 1,690,986 | 44,875 |
| Trigrams | 2,121,785 | 62,585 |
| Training sentences | 281,300 (64% garbage) | 764,699 (clean) |
| Training time | ~684s | ~31s |

## 4. Benchmark Results

```
Phrase                         Old        New        Delta
--------------------------------------------------------------
今天 天气 怎么样                  -12.673    -13.078    -0.405 LOSS
晚上 吃 什么                    -22.664    -21.416    +1.249 WIN
我 喜欢                        -9.969     -9.895     +0.074 WIN
今天 下午                      -15.342    -13.519    +1.823 WIN
人工 智能 的 发展 趋势            -27.408    -36.054    -8.646 LOSS
机器 学习 算法 优化               -23.256    -22.614    +0.641 WIN
python 开发                   -27.343    -27.290    +0.053 WIN
docker 部署                   -27.893    -27.730    +0.163 WIN
transformer 模型               -28.150    -27.884    +0.266 WIN
OpenAI                       -8.504     -8.586     -0.082 LOSS
人工智能                       -8.352     -7.274     +1.078 WIN
机器学习                       -20.000    -20.000    +0.000 TIE
自然 语言 处理                   -14.224    -26.656   -12.432 LOSS

Result: 8 wins, 4 losses, 1 tie
```

## 5. Decision

**Do NOT replace nian.nrgm with nian-v2.nrgm.**

Reasons:
1. 8/13 wins is not a decisive improvement (user requirement: "明显提升")
2. Long phrases perform worse due to bigram coverage gap (45K vs 1.69M)
3. Template-based generation cannot match the vocabulary diversity of real text
4. The old model, despite being trained on flawed data, has better bigram coverage from sheer volume

## 6. Recommendations

1. **Acquire real Chinese corpus** — Wikipedia dump, news articles, or public datasets are essential for vocabulary diversity + natural collocations
2. **Template corpus is useful as SUPPLEMENT** — not as primary training data
3. **Target vocabulary: 100K-200K real words from real text**
4. **min_bigram_count=2 is correct** — preserves more context without introducing noise
5. **The analysis pipeline is sound** — Phase 1 correctly identified the garbage corpus issue
