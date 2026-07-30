# NianIME Language Model Resources

Runtime resource directory for the language model that the `NgramLoader`
reads at startup. This is the deploy target — model training assets live
in `models/` and are synced here via `tools/deploy_model.ps1`.

## Quick Deploy

```powershell
.\tools\deploy_model.ps1 -CopyReport
```

This copies the locally provisioned `models/production/nian.nrgm` (and its
report) into `data/language/`, ready for runtime loading. Production `.nrgm`
binaries are intentionally not tracked by Git and must be obtained through the
project release or controlled artifact channel.

## Model Evolution

### v1 — Initial Baseline

- **File:** `models/releases/nian-v1-initial/nian.nrgm`
- **Vocabulary:** 137,216
- **Bigrams:** 1,690,986
- **Trigrams:** 2,121,785
- **Size:** 46.8 MB
- **Tokenizer:** NianTokenizer (FMM, dictionary-based, no jieba)
- **Corpus:** ~200K sentences from Chinese Wikipedia API + existing corpus
- **Notes:** First dictionary-based training. Eliminated jieba HMM errors and
  template-generated garbage from previous attempts. Established the
  NianTokenizer + production dictionary vocabulary pipeline.

### v2 — Experiment (pre-v3)

- **File:** `models/experiments/nian-v2/nian.nrgm`
- **Vocabulary:** 57,992
- **Bigrams:** 44,875
- **Trigrams:** 62,585
- **Size:** 7.7 MB
- **Notes:** Small-scale experimental model. Vocab and ngram counts too
  small for production use. Kept as experiment reference.

### nian-domain — Experiment

- **File:** `models/experiments/nian-domain/nian-domain.nrgm`
- **Vocabulary:** 23,500
- **Size:** 3.8 MB
- **Notes:** Domain-enhanced experimental model. Not deployed.

### context-test — Experiment

- **File:** `models/experiments/context-test/context_test.ngram`
- **Size:** 6 KB
- **Notes:** Minimal context test model for unit testing.

### Current — Production Candidate (v3)

- **File:** `models/production/nian.nrgm`
- **Vocabulary:** 250,000
- **Bigrams:** 1,105,627
- **Trigrams:** 1,748,064
- **Size:** 47.0 MB
- **Tokenizer:** NianTokenizer (FMM, dictionary-based, no jieba)
- **Corpus:** 389,283 sentences; ~200K from Chinese Wikipedia API + existing
  real text corpus + 1,055 mixed CJK/English technical sentences
- **Vocabulary source:** 6 production dictionaries (core, tech, en, brand,
  place, internet) + 954 supplementary English tech terms (Python, Docker,
  Kubernetes, Transformer, etc.) — kaomoji/emoji excluded
- **Dictionary hit rate:** 88.69%

### Benchmark: v1 → Current

Benchmark uses NianTokenizer + 29 test cases across 5 categories.
Delta = new_avg_log - old_avg_log (higher is better).

| Category      | v1 avg   | Current avg | Delta     |
|---------------|----------|-------------|-----------|
| Daily         | -7.49    | -7.50       | -0.01     |
| Long          | -6.99    | -6.96       | +0.03     |
| Tech          | -14.06   | -7.67       | +6.39     |
| English       | -15.32   | -15.33      | -0.01     |
| Mixed CJK/EN  | -9.95    | -3.97       | +5.98     |
| **Overall**   | **-10.29** | **-8.32** | **+1.97** |

Key findings:

- **Tech scenarios:** massive improvement (+4.2 to +10.0 per case) due to
  supplementary tech vocabulary (Python, Docker, Transformer, etc.) now
  present in the model's vocabulary.
- **Mixed CJK/English:** all 5 cases improved (+5.3 to +6.9) — previously
  OOV English tech terms now have proper bigram context.
- **Daily / English:** delta within float32 noise (< 0.01), no real
  degradation.

## Directory Layout

```
models/
├── production/
│   ├── nian.nrgm                 # Current production candidate (v3)
│   └── nian.nrgm.report.json     # Build report for production model
├── releases/
│   └── nian-v1-initial/
│       ├── nian.nrgm             # v1 baseline (first training)
│       └── core.report.json      # Original report
├── experiments/
│   ├── nian-v2/
│   │   ├── nian.nrgm             # v2 experiment
│   │   └── nian-v2.nrgm.report.json
│   ├── nian-domain/
│   │   ├── nian-domain.nrgm      # Domain-enhanced experiment
│   │   └── nian-domain.nrgm.report.json
│   └── context-test/
│       ├── context_test.ngram   # Minimal test model
│       └── context_test.ngram.report.json
└── benchmarks/
    ├── nian_training_report.json # v3 training report
    ├── corpus_report.json        # v3 corpus statistics
    ├── holdout.txt               # Holdout evaluation set
    ├── nian.benchmark.json       # Benchmark results
    ├── nian.eval.json            # Evaluation results
    └── nian.eval_wiki.json      # Wikipedia evaluation results
```

## Model Lifecycle

```
Train (models/)  →  Release (deploy)  →  Runtime (data/language/)
```

1. **Training** produces a new model in `models/production/`.
2. **Evaluation** verifies the model passes all benchmarks.
3. **Deploy** copies the approved model to `data/language/` for runtime use.

### Deploy Command

```powershell
# Deploy production model (interactive)
.\tools\deploy_model.ps1

# Deploy with report JSON
.\tools\deploy_model.ps1 -CopyReport

# Force overwrite without prompt
.\tools\deploy_model.ps1 -Force

# Deploy a custom experiment model
.\tools\deploy_model.ps1 -Source models/experiments/nian-v2/nian.nrgm -Force
```

### Runtime Loading

The runtime does **not** read `models/` directly. The host application
must set `EngineConfig.language_model_resource` to the deployed path:

```cpp
nian::core::EngineConfig config;
config.language_model_resource = "data/language/nian.nrgm";
config.dictionary_resource_provider = /* your IResourceProvider */;
engine->Init(config);
```

If `language_model_resource` is empty, the runtime operates without
language model scoring (LM feature = 0).

## Training

To reproduce the current production model, see
`tools/ngram_builder/train_v3.py`. The pipeline:

1. Extract vocabulary from `data/dictionary/` (core, tech, en, brand, place,
   internet) + supplementary tech terms
2. Tokenize with NianTokenizer (forward maximum matching, no jieba)
3. Clean corpus (NFKC, dedup, filter garbage)
4. Count ngrams (unigram, bigram, trigram)
5. Calculate MLE log probabilities (float32)
6. Compile to `.nrgm` binary format (`.ngram v1`)

Full documentation: `docs/nian_lm_v3_report.md`
