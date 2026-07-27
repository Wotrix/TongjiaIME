# NianIME N-gram Runtime Evaluator

Offline diagnostic tool that loads a compiled .ngram model with the exact C++
NgramModel used by NianIME, evaluates ranking cases, and produces a JSON report.

## Build

```powershell
cd build
cmake .. -DNIAN_BUILD_NGRAM_RUNTIME_EVAL=ON
cmake --build .
```

Requires CMake 3.25+ and a C++17 compiler (MSVC or Clang/GCC).

## Usage

```powershell
nian_ngram_runtime_eval --model golden.ngram --cases ranking_cases.tsv --output report.json
```

Arguments: --model (compiled .ngram path), --cases (TSV fixture), --output (report path).

## Test Fixture

ranking_cases.tsv contains 6 cases with 8 tab-separated columns:
case_id, context_words, candidate_word, candidate_words, frequency, path_score, default_best, lm_best.

## Integration Test

```powershell
ctest --test-dir build -R ngram-runtime-eval --output-on-failure
```

The CMake test loads golden.ngram with ranking_cases.tsv and writes
ranking_report.json to the build directory.

## Report

Output JSON includes model metadata, each case with actual vs expected best
candidates for both baseline (language=0.0) and LM (language=0.4) rankers,
and boolean match flags for both configurations.
