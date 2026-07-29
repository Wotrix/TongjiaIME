# NianIME Language Model — Release Note

## core50k.ngram — Current Position

This is an **experimental validation model**, not a production release.

It proves the complete pipeline (corpus -> compile -> evaluate) works end-to-end
with real Chinese Wikipedia data. The measured quality (PPL 363, OOV 0.93%) is
sufficient to evaluate the CandidateRanker contribution once the C++ runtime is
available.

## Key Metrics

- 76 MB, under 128 MB budget
- Deterministic build (sorted input + stable hash)
- C++-compatible backoff (verified at Python layer)

## What is Missing for Production

### Must have before general.ngram release

1. C++ Runtime validation (ctest + nian_ngram_runtime_eval)
2. Python vs C++ query consistency (unigram/bigram/trigram/fallback)
3. CandidateRanker end-to-end benchmark (frequency vs frequency+ngram)
4. IME Top-K improvement measurement
5. Git LFS or GitHub Release Asset policy for binary files
6. Source manifest with license, attribution, and reproduction steps

### Nice to have

- Full ~1.4M page Wikipedia training
- Model quantization (float16 log probabilities)
- Alternative smoothing (Kneser-Ney)
- Domain-adaptive vocabulary (technical + general)

## Recommendation

Do not promote core50k.ngram to production without:

1. C++ compilation + ctest passing
2. Python/C++ score consistency verified
3. CandidateRanker benchmark showing measurable Top-K improvement

Once those three gates are met, train general.ngram with the same probe B
thresholds (5/4/3, 200K vocab) on the full Wikipedia corpus (~1.4M pages).
Expected model size: ~200-300 MB (requires Git LFS).

## Blockers for This Environment

- cmake/ninja/MSBuild not available
- C++ compilation not possible
- CTest not executable
