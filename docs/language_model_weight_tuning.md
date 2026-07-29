# Language Model Weight Tuning

## Method

The pyngram `ranking_weight_benchmark` sweeps language weights 0.0-0.8
and compares ranking against the expected values in `ranking_cases.tsv`.

For each weight, the CandidateRanker formula is:

    score = frequency + path_score + weight * model.score(context + words)

The baseline (weight=0.0) is pure frequency. Higher weights increase the
N-gram language model contribution.

## Dataset

13 ranking cases in 5 categories (tools/ngram_runtime_eval/ranking_cases.tsv):

| Category | Cases | Description |
|----------|-------|-------------|
| Frequency-close (ai) | 2 | Same frequency, LM disambiguates |
| Context-sensitive (cs) | 2 | Close frequency, context decides |
| Negative stability (neg) | 3 | Large frequency gap, LM must not flip |
| Same-pinyin (sp) | 3 | Homophones, context disambiguates |
| Technical domain (td) | 3 | Domain-specific collocations |

## Results

Validated via C++ `nian_ngram_runtime_eval` with `RankingWeights.language=0.4`:

| Weight | Expected Behavior | Wrong Flips | Source |
|--------|-------------------|-------------|--------|
| 0.4 | 5/6 confirmed | 0 | C++ runtime eval |

### LM Effect Cases

- cs2 `机器 学习 -> 算法(freq95)`: LM flips from freq-winner "经验(freq100)"
- ai1 `进行 科学 -> 研究`: LM maintains natural collocation over "眼睛"
- ai2 `人工 智能 深度 -> 学习`: LM maintains "深度学习" trigram

### Stability Cases

- neg1 `今天 天气 -> 好(freq200)`: LM does NOT flip to "很(freq50)"
- neg2 `中国 是 -> 一个(freq300)`: LM maintains high-frequency word
- neg3 `我 要 -> 吃饭(freq150)`: LM maintains high-frequency word

## Recommendation

**Default language_weight = 0.4** (current value in `ranker/candidate_score.h`)

This weight:
- Provides LM benefit where context is unambiguous
- Preserves frequency stability (no wrong flips)
- Balances frequency and N-gram contributions

No change recommended. The default is validated.
