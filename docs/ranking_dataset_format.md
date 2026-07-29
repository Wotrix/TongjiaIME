# Ranking Benchmark Dataset Format

## Purpose

Fixed, version-controlled test data for CandidateRanker evaluation.
Python-only benchmark (tools/ngram_benchmark/) validates language scores
but does not simulate ranking comparison.

## File Format (TSV)

```
pinyin  candidate_word  candidate_pinyin  frequency  path_score  correct
```

Example:
```
wo yao chi fan  我要吃饭  wo yao chi fan  100  0.5  1
wo yao chi fan  我药吃饭  wo yao chi fan  20   0.3  0
wo yao chi fan  我要迟饭  wo yao chi fan  15   0.2  0
```

Each pinyin input has multiple candidate rows (same pinyin), one marked correct.

## Fields

| Field | Type | Description |
|-------|------|-------------|
| pinyin | string | Pinyin input (space-separated syllables) |
| candidate_word | string | Chinese candidate text |
| candidate_pinyin | string | Pinyin matching the candidate |
| frequency | uint32 | Dictionary frequency |
| path_score | double | Decoder path score (0.0-1.0) |
| correct | 0 or 1 | 1 if this is the expected output |

## Categories

Test sets in tests/language/ are pre-tokenized text, not pinyin-candidate format.
The full ranking benchmark needs both:

1. Sentence-level perplexity (from tests/language/*.txt)
2. Pinyin-candidate ranking (from ranking benchmark TSV)

## Usage

Fed to C++ nian_ngram_runtime_eval as --cases TSV input.

Python benchmark (tools/ngram_benchmark/) measures PPL/OOV only and cannot
simulate ranking.
