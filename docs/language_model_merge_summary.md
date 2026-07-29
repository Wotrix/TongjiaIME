# Language Model Infrastructure — Merge Review Summary

**Branch:** feature/core-ngram-training
**Commits:** 16
**Tests:** 99/99 passed

## What is Included

| Module | Files | Status |
|--------|-------|--------|
| N-gram format | pyngram/format.py | Compiler + validator |
| Runtime | pyngram/runtime.py | Query API, 10 tests |
| Builder | tools/ngram_builder/ | CLI + 75 tests |
| Corpus pipeline | wiki_corpus, segmenter, prepare_wiki_corpus | End-to-end verified |
| Evaluator | evaluate.py | Holdout PPL/OOV |
| Benchmark | tools/ngram_benchmark/ | Python-only LM scoring |
| C++ eval (source) | tools/ngram_runtime_eval/ | Requires local cmake build |
| Test fixtures | tests/language/ | 4 categories (60 examples) |
| Regression test | test_model_regression.py | 14 model validation tests |
| Docs | docs/ | 8 docs covering architecture, eval, release, training |

## What is NOT Included

| Item | Reason |
|------|--------|
| C++ runtime verification | No cmake/ninja in current environment |
| CandidateRanker benchmark | Requires full C++ pipeline |
| general.ngram production model | Requires C++ validation first |
| Model binary (core50k.ngram) | On disk, not committed (76 MB, needs Git LFS) |
| Evaluation reports (JSON) | On disk, not committed (derived from model) |

## Merge Recommendation

**READY to merge**, with the following notes:

1. All Python code passes 99/99 tests
2. C++ runtime evaluation source files are included but not compiled here
3. C++ validation must be performed locally before releasing general.ngram
4. Model binary is excluded from Git (requires Git LFS or GitHub Releases)

## Post-Merge Steps

1. Checkout main branch
2. Build C++ evaluator locally:
   cmake -B build -GNinja -DNIAN_BUILD_NGRAM_RUNTIME_EVAL=ON
3. Run ctest --test-dir build -R ngram-runtime-eval
4. Verify Python vs C++ score consistency
5. Run CandidateRanker ranking benchmark
6. If all gates pass: train general.ngram

## Blockers for Production

- C++ build environment recovery
- ctest + validation execution
- Git LFS or Release Asset policy decision
