# ECDICT English Dictionary Integration

## Overview

NianIME v0.3.2 integrates ECDICT (https://github.com/skywind3000/ECDICT) as a new English word source, producing `en.ndict` alongside the existing Chinese dictionaries.

## ECDICT Source

| Property | Value |
|----------|-------|
| Repository | https://github.com/skywind3000/ECDICT |
| Format | CSV (770,611 rows) |
| Columns | word, phonetic, definition, translation, pos, collins, oxford, tag, bnc, frq, exchange, detail |
| License | MIT |

## Filtering Rules

| Rule | Purpose |
|------|---------|
| Remove single-character words | Noise reduction |
| Keep words with Collins >= 1 star | High-frequency standard English |
| Keep words with Oxford 3000 flag | Core vocabulary |
| Keep words with BNC > 100 | Common usage |
| Keep curated keyword sets | Tech, brand, common words |
| Remove non-ASCII words | Only standard English |
| Remove words > 40 chars | Noise reduction |

## Curated Keyword Sets

- **en_tech** (132 words): Python, JavaScript, Docker, Kubernetes, LLM, ChatGPT, etc.
- **en_brand** (80 words): Google, GitHub, OpenAI, TikTok, Notion, etc.
- **en_common** (1,625 words): hello, computer, family, school, etc.

## Final Output

| Metric | Value |
|--------|-------|
| Total entries | 46,038 |
| Dictionary keys | 45,953 |
| en.dict size | 1,093 KB |
| en.ndict size | ~3 MB |
| Category: en | 44,202 |
| Category: en_common | 1,625 |
| Category: en_tech | 132 |
| Category: en_brand | 80 |

## ndict Integration

The `en` dictionary type was added to `DICT_TYPES` in `build_ndict.py`.

English words use their lowercase spelling as the pinyin key: `python` -> `python`, `GitHub` -> `github`.

This is compatible with the ndict DAT trie format which accepts ASCII lowercase pinyin.

## Pipeline

```
ECDICT CSV (770K rows)
    -> ecdict_source.py (filter + clean)
    -> generated/en.dict (46K entries)
    -> build_ndict.py (DAT trie)
    -> data/dictionary/en.ndict
```

## Future: Language Model Tokenizer

For NianIME ngram training, the tokenizer must preserve English words as whole tokens:
- Input: "I use Python"
- Tokens: "I", "use", "Python" (NOT "P", "y", "t", "h", "o", "n")
