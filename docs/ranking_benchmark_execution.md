# CandidateRanker Ranking Benchmark — Execution Procedure

**Status:** Procedure document. Cannot run without C++ build environment.

## Prepare

```powershell
# Build C++ evaluator
cd build
cmake .. -GNinja -DNIAN_BUILD_NGRAM_RUNTIME_EVAL=ON
ninja nian_ngram_runtime_eval

# Verify with CTest (6 ranking cases)
ctest --test-dir . -R ngram-runtime-eval --output-on-failure

# Check ranking report
cat build/ranking_report.json
```

The CTest fixture uses:
- golden.ngram (small test model)
- ranking_cases.tsv (6 ranking cases)

## Full Benchmark

Replace golden.ngram / ranking_cases.tsv with core50k.ngram and the full test set:

```powershell
./build/nian_ngram_runtime_eval     --model data/language/core50k.ngram     --cases tools/ngram_runtime_eval/ranking_cases.tsv     --output build/ranking_report.json
```

The evaluator loads core50k.ngram via NgramModel::Load (mmap),
creates two CandidateRanker instances:
- Baseline: RankingWeights.language = 0.0 (no LM)
- Enhanced: RankingWeights.language = 0.4 (with LM)

Each TSV case is evaluated with both rankers. Output is JSON with per-case
expected vs actual best, and match flags for both configurations.

## Python vs C++ Consistency

After C++ validation succeeds, compare 4 specific queries:

| Query | Python (pyngram) | C++ (NgramLoader) | Tolerance |
|-------|-----------|------|-----------|
| unigram | word_id -> log_prob | unigram lookup | 0.001 |
| bigram | (prev, word) -> log_prob | bigram lookup | 0.001 |
| trigram | (a, b, c) -> log_prob | trigram lookup | 0.001 |
| OOV fallback | returns -20.0 | returns kFloorLogProbability | exact |

Record results in ngram_runtime_consistency_report.json.
