# NianIME Language Model Analysis — v0.3 Phase 1

## 摘要

当前 `nian.nrgm`（55.7 MB, 137K vocab, 1.69M bigram, 2.12M trigram）实际输入法体验不如旧版 Wikipedia 训练模型。经审计，根因在训练语料——**64% 的句子（180K/281K）由随机拼词 + jieba 再分词产生，token 序列不构成自然语言。**

## 1. 训练语料审计

### 1.1 语料组成

| 文件 | 句数 | Token 数 | 来源 |
|------|------|----------|------|
| zh_common/daily_freq.txt | 100,000 | 1,087,271 | **随机拼词+jieba（垃圾）** |
| zh_common/compound.txt | 80,000 | 1,263,452 | **随机拼词+jieba（垃圾）** |
| zh_common/daily.txt | 35,000 | 194,580 | 模板生成（有限模式） |
| zh_news/news.txt | 20,000 | 133,787 | 模板生成 |
| zh_tech/tech.txt | 15,000 | 102,296 | 模板生成 |
| zh_internet/internet.txt | 10,000 | 67,832 | 模板生成 |
| en_common/daily.txt | 10,000 | 56,103 | 模板生成 |
| en_tech/tech.txt | 5,000 | 39,748 | 模板生成 |
| mixed/mixed.txt | 5,000 | 36,367 | 模板生成 |
| zh_wiki/wiki.txt | 1,264 | 34,000 | **Wikipedia 真实文本** |

### 1.2 关键问题：随机拼词 + 再分词

`daily_freq.txt` 和 `compound.txt` 的生成逻辑：

```python
# 错误做法：
words = weighted_random_sample(word_pool, length)  # 随机选词
raw = "".join(words)                                  # 直接拼接
tokens = jieba.lcut(raw)                             # jieba 分词
```

结果：随机拼接产生的字符串 "全国丰富实验在单网络作里" 被 jieba 强制分词，产生 "作里"、"抢英"、"没天会" 等不存在的 token。

### 1.3 Token 分布异常

- 单字 token 占 top 1000 的 **27.8%**（278/1000）
- 结构词（的/了/在/和/是/都）占全部 token 的 **5.33%**
- 平均句长 10.7 tokens，但 compound.txt 达到了 15.8（长句 = 更多随机组合）

## 2. 运行时评分算法

C++ `NgramModel::score()` 实现：**trigram backoff → bigram backoff → unigram fallback**

```cpp
for (size_t index = 0; index < ids.size(); ++index) {
    float probability = kFloorLogProbability;
    if (ids[index] < vocab_count) {
        bool found = false;
        // 1. Try trigram
        if (index >= 2 && ...)
            found = LookupTrigram(ids[index-2], ids[index-1], ids[index], prob);
        // 2. Backoff to bigram
        if (!found && index >= 1 && ...)
            found = LookupBigram(ids[index-1], ids[index], prob);
        // 3. Fallback to unigram
        if (!found)
            probability = LookupUnigram(ids[index]);
    }
    total += probability;
}
return total / ids.size();  // average log probability
```

评分算法本身没有问题。问题在于概率表是从垃圾语料中学习的。

## 3. 新模型为什么比旧模型差

| 维度 | 旧模型 (v0.2.7 Wikipedia) | 新模型 (v0.2.9) |
|------|--------------------------|-----------------|
| 语料来源 | Wikipedia 真实句子 | 模板 + 随机拼词 |
| 句数 | 2,181,715 | 281,300 |
| 真实自然语言占比 | **100%** | **~1%**（仅 1,264 句维基） |
| Bigram 质量 | 基于真实共现 | 基于随机共现 |
| 中文短语连续性 | 自然 | 断裂 |
| 口语覆盖 | 百科文体 | 无 |

**结论：新模型的 bigram/trigram 概率学的是噪声分布，而非真实语言模式。虽然 PPL 数值上看似乎有竞争力，但在实际输入法场景中——用户输入的是真实自然语言——模型的概率估计完全偏离。**

## 4. Tokenizer 一致性

- 训练：`NianJiebaSegmenter`（jieba + HMM=False + 可选用户词典）
- 运行时预处理：调用方负责在 `score()` 前分词
- 格式：pretokenized（空格分隔的 token）

**训练和运行时 tokenizer 一致，没有问题。**

## 5. Phase 2 行动建议

1. **彻底重建语料**——禁止随机拼词 + 再分词的生成方式
2. **优先使用真实文本**——Wikipedia API、公开语料、网络文本
3. **保留自然句子结构**——不破坏原始句子的语序和分词
4. **扩大规模**——目标 ≥ 50 万句真实语料
5. **领域覆盖**——60% 通用、25% 输入习惯、15% 技术增强
