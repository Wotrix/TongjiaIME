# C++ Runtime Validation Checklist

Run these commands locally after setting up a C++ build environment.

## Prerequisites

- CMake >= 3.25
- Ninja or MSBuild
- C++17 compiler (MSVC, Clang, or GCC)

## Build

```powershell
cmake -B build -GNinja -DNIAN_BUILD_NGRAM_RUNTIME_EVAL=ON
ninja -C build nian_ngram_runtime_eval
```

## Run CTest

```powershell
ctest --test-dir build -R ngram-runtime-eval --output-on-failure
```

## Manual Evaluation

```powershell
./build/nian_ngram_runtime_eval ^
    --model data/language/core50k.ngram ^
    --cases tools/ngram_runtime_eval/ranking_cases.tsv ^
    --output build/ranking_report.json
```

## Validation Items

- [ ] mmap load: NgramLoader::Load returns true
- [ ] byte order matches expected endianness

- [ ] cmake configure succeeds (NIAN_BUILD_NGRAM_RUNTIME_EVAL=ON)
- [ ] ninja build succeeds (0 warnings with /W4 /WX)
- [ ] CTest passes (ngram-runtime-eval)
- [ ] model loaded: NgramModel::Load returns true
- [ ] header magic/version/CRC matches ngram_format.h
- [ ] vocabulary query returns expected word IDs
- [ ] unigram log probabilities are finite and non-positive
- [ ] bigram/trigram lookups return correct values
- [ ] Python vs C++ score matches within 0.001

## CandidateRanker Benchmark

After verification, run the C++ benchmark with core50k.ngram:

```powershell
./build/nian_ngram_runtime_eval ^
    --model data/language/core50k.ngram ^
    --cases tools/ngram_runtime_eval/ranking_cases.tsv ^
    --output build/ranking_report.json
```

Compare ranking with and without model:
- RankingWeights.language = 0.0 (no LM)
- RankingWeights.language = 0.4 (with LM)
