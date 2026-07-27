# NianIME `core.ngram` Production Training Design

Date: 2026-07-27

Status: approved for implementation

## 1. Objective

Produce NianIME's first natural-corpus-trained, reproducible, publishable candidate
language model at `data/language/core.ngram` without changing the existing C++
runtime or the fixed `.ngram v1` binary format.

The result must be a real sparse unigram/bigram/trigram model built from licensed
Chinese prose. Synthetic sentences may be used for tests, but they must not be
represented as production training data.

## 2. Scope

This stage includes:

- acquiring and recording an immutable Chinese Wikipedia corpus snapshot;
- extracting article prose and producing sentence-per-line text;
- deterministic Chinese word segmentation;
- compiling the pre-tokenized corpus with the existing `ngram_builder`;
- evaluating model coverage, ranking behavior, size, loadability, and latency;
- generating a build report, source manifest, and release recommendation.

This stage does not modify:

- `src/input` or the C++ language-model runtime;
- `Engine`, `Dictionary`, `Decoder`, or `CandidateGenerator`;
- `.ndict` or `.ngram v1` layouts;
- the raw production corpus into a Git-tracked artifact.

## 3. Considered Approaches

### 3.1 Chinese Wikipedia plus deterministic segmentation — selected

Use an official Chinese Wikipedia article dump, pin the immutable dated artifact
and checksum, extract prose, and segment it with a pinned lightweight tokenizer.

Advantages:

- natural modern Chinese at useful scale;
- public provenance and explicit attribution requirements;
- reproducible acquisition and preprocessing;
- sufficient breadth for a first general-purpose model.

Limitations:

- encyclopedic style underrepresents chat, news, and conversational input;
- markup cleanup and segmentation require a carefully pinned preprocessing step;
- source and tokenizer attribution must accompany a published model.

### 3.2 Dictionary/template bootstrap model — rejected for production

This is fast and useful for smoke tests, but it learns template regularity rather
than language usage. It may remain a test strategy but cannot satisfy the current
production-model objective.

### 3.3 Wait for a curated pre-tokenized corpus — deferred

A manually curated corpus could provide higher segmentation quality, but no such
licensed input currently exists in the repository. Waiting would block the first
model without improving the existing pipeline.

## 4. Source and Licensing Policy

The acquisition step resolves the official `latest` pointer once, then records and
uses only its immutable dated dump URL. The build must not continue from a moving
`latest` URL.

The source manifest must contain:

- dump name and publication date;
- immutable source URL;
- downloaded byte size and SHA256;
- upstream license pages and required attribution;
- extraction, filtering, and segmentation versions;
- inclusion and exclusion rules;
- reviewer and review date;
- generated corpus and model SHA256 values.

If source terms do not clearly permit the intended model distribution, training
may continue for local evaluation, but `core.ngram` must not be published.

Raw dumps, extracted article text, segmented corpus, spill runs, and temporary
files remain outside the Git worktree. Only scripts, manifests without local
machine paths, reports, and small fixtures may be committed.

## 5. Reproducible Data Flow

```text
immutable Wikipedia dump
        |
        v
streaming XML/article extraction
        |
        v
prose filtering and sentence splitting
        |
        v
deterministic Chinese word segmentation
        |
        v
strict UTF-8 pre-tokenized sentence corpus
        |
        v
existing tools/ngram_builder/build_ngram.py
        |
        v
candidate core.ngram + report.json
        |
        v
C++ loader, ranking, quality, and performance evaluation
```

Every stage publishes output atomically and records the input hashes that produced
it. A partial or interrupted run must not be mistaken for a complete corpus or
model.

## 6. Extraction and Normalization

The extractor operates in streaming mode so the complete XML dump is never held
in memory.

Include:

- current revisions from the main article namespace;
- ordinary prose paragraphs and headings that contain natural language;
- Chinese, ASCII words, and numbers that survive normal cleanup.

Exclude:

- redirects and non-article namespaces;
- templates, tables, galleries, category/index markup, references, and citations;
- URLs, HTML/XML fragments, isolated punctuation, and control characters;
- source code and formula-heavy blocks;
- abnormally long tokens, lines, or repeated boilerplate;
- empty and duplicate normalized sentences.

Normalization uses Unicode NFKC and the same token-edge rules documented by the
existing builder. Sentence boundaries become line boundaries. Boundary markers
such as `<s>`, `</s>`, and `<unk>` are not emitted because the current runtime does
not inject or interpret them.

The extractor reports article, paragraph, sentence, token, rejection, and duplicate
counts. Any malformed input or checksum mismatch fails the stage.

## 7. Deterministic Segmentation

Use a pinned lightweight Jieba release in offline preprocessing only. It is not a
runtime dependency and is not linked into NianIME.

Configuration:

- disable HMM-based unknown-word inference;
- preserve contiguous ASCII words and numeric forms;
- derive an optional user dictionary from the locally generated `core.dict` and
  `tech.dict` resources;
- cap the added core lexicon by source frequency to prevent obscure long entries
  from dominating word boundaries;
- record tokenizer version, source revision, settings, and every dictionary SHA256;
- process sentences in stable article and sentence order.

The pilot compares the pinned base tokenizer with the NianIME-assisted tokenizer.
The assisted tokenizer is accepted only if manual samples show improved input-method
word boundaries without a material rise in pathological long tokens. The selected
configuration is frozen before the full build.

The formal `ngram_builder` input remains pre-tokenized text. The builder's
experimental `simple` tokenizer is not used for production training.

## 8. Training Strategy

Training has two phases.

### 8.1 Pilot

Use a deterministic article subset selected by a stable hash of article identity.
The pilot measures:

- token and vocabulary distributions;
- unigram, bigram, and trigram distinct counts;
- pruning effects at several minimum-count thresholds;
- estimated full model size;
- segmentation samples and malformed-output rates;
- end-to-end throughput and estimated full-run duration.

### 8.2 Full build

Initial parameters:

```text
order                 = 3
max-vocabulary        = 200000
min-unigram-count     = 5
min-bigram-count      = 3
min-trigram-count     = 2
max-model-entries     = 5000000 per section
```

These are starting parameters, not permission to exceed runtime budgets. Pilot
results may raise minimum counts before the full run. They must not silently lower
quality or size safeguards.

The primary release target is at most 128 MiB. If the candidate exceeds the target,
increase trigram, then bigram minimum counts and rebuild. Do not truncate records
by nondeterministic insertion order. Vocabulary selection and record ordering remain
those of the existing deterministic builder.

The model stores sparse MLE natural-log probabilities as float32 and relies on the
existing runtime's trigram-to-bigram-to-unigram-to-floor fallback. It does not add
Add-one entries, context hashes, backoff tables, SHA256 fields, or a footer.

## 9. Holdout and Evaluation

Before training, articles are assigned deterministically to training and holdout
partitions by stable hash. The default split is 95% training and 5% holdout. No
holdout sentence may appear in the training corpus after normalization and
deduplication.

Evaluation includes:

### 9.1 Binary and reproducibility checks

- all Python builder tests pass;
- the current C++ `NgramLoader` mmap-loads the generated model;
- Header offsets, counts, file size, CRC32, and external SHA256 agree;
- two builds from identical pinned inputs and parameters are byte-identical;
- unigram word IDs are continuous and all references are in range.

### 9.2 Corpus metrics

- training and holdout sentence/token counts;
- vocabulary size and token coverage;
- bigram and trigram hit rates;
- OOV rate;
- average runtime score on holdout sequences using the current floor fallback;
- top words and N-grams for manual corruption/leakage inspection.

### 9.3 Ranking quality

Create a tracked, small evaluation fixture of representative pinyin inputs and
expected Chinese phrases. Compare:

- dictionary-frequency-only ranking;
- current Ranker with the candidate language model.

Report top-1 accuracy, mean reciprocal rank, improved cases, regressed cases, and
ties. No candidate is accepted if improvements are limited to corpus artifacts or
if common-input regressions remain unexplained.

### 9.4 Performance

Measure:

- model file size;
- cold and warm mmap load times;
- lookup and candidate-ranking latency distributions;
- process memory before and after mapping;
- representative Engine end-to-end latency.

The candidate must retain millisecond-level interactive behavior on the available
development machine.

## 10. Outputs

Local training outputs:

- `data/language/core.ngram`;
- `data/language/core.ngram.report.json`;
- corpus preparation reports and checksums outside Git;
- holdout and ranking evaluation reports.

Tracked outputs:

- corpus preparation and evaluation scripts;
- updated `tools/ngram_builder/corpus/source_manifest.md`;
- reproducible command documentation;
