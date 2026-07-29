# NianIME N-gram Benchmark

Python-only language model evaluation tool.

## Usage

```powershell
python tools/ngram_benchmark/benchmark.py ^
    --model data/language/core50k.ngram ^
    --holdout tests/language/common.txt ^
    --output benchmark_report.json
```

Use --input as alias for --holdout.

## Arguments

| Argument | Description |
|----------|-------------|
| --model | Path to .ngram model file (required) |
| --holdout | Path to holdout corpus (required) |
| --input | Alias for --holdout |
| --output | Path to output JSON report (required) |
| --max-sentences | Limit number of sentences processed |

## Input Format

Pre-tokenized text, one sentence per line, space-separated tokens:

```
人工 智能 正在 改变 世界
今天 天气 真 好
```

Lines starting with # and blank lines are skipped.

## Output Format

```json
{
  "benchmark_version": 1,
  "model_path": "...",
  "perplexity": 363.15,
  "oov_rate": 0.00934,
  "sentences": 109341,
  "tokens": 3874760
}
```

## Test Fixtures

| File | Description |
|------|-------------|
| tests/language/common.txt | Common Chinese sentences |
| tests/language/tech.txt | Technical domain sentences |
| tests/language/ambiguous.txt | Pinyin ambiguity pairs |
| tests/language/context.txt | Natural vs scrambled contrast |
