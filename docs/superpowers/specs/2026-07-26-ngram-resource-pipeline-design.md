# NianIME v0.3 Reproducible N-gram Resource Pipeline Design

## Goal

Extend the existing offline `tools/ngram_builder` prototype into a reproducible
corpus-to-model pipeline that compiles traceable, whitespace-tokenized UTF-8
sentence corpora into a publishable `core.ngram` resource. The generated file
must be byte-layout compatible with the already merged C++ `.ngram v1`
runtime and load successfully through the unchanged `NgramLoader`.

This is the second stage of NianIME v0.3. The language model runtime, engine
integration, candidate ranker, and initial builder already exist.

## Constraints and Non-goals

- Do not modify `src/input`, the C++ runtime, `Engine`, `Dictionary`,
  `CandidateGenerator`, `Decoder`, DAG/Viterbi logic, DAT Trie, `.ndict`, or
  the `.ngram v1` binary layout.
- Do not add a second `.ngram` format, context hashes, a binary footer, or a
  SHA256 field to `.ngram`.
- Do not add a Python runtime dependency to the input method. All Python code
  remains an offline resource-build tool.
- Do not add large NLP or machine-learning frameworks or online services.
- Do not claim automatic Chinese word segmentation quality. Formal model
  training uses pre-tokenized text.
- Do not add Add-one, Katz, Kneser-Ney, or another new smoothing algorithm in
  this stage. The current runtime fallback semantics remain unchanged.
- Keep the tool cross-platform and compatible with the repository's supported
  Python environment. The emitted model remains little-endian as required by
  `.ngram v1`.

## Existing Runtime Contract

The compiler must mirror `src/input/language/ngram_format.h` exactly:

- Magic: `NIANGRM\0`
- Version: `1`
- Byte order marker: `0x01020304`
- Packed header size: 112 bytes
- `VocabularyRecord`: 16 bytes
- `UnigramRecord`: 8 bytes
- `BigramRecord`: 12 bytes
- `TrigramRecord`: 16 bytes
- CRC32: `NgramHeader.content_crc32`, calculated over all bytes following the
  header

The file sections are:

1. `NgramHeader`
2. vocabulary records
3. UTF-8 vocabulary blob
4. unigram records
5. bigram records
6. trigram records

All section offsets remain 8-byte aligned. The vocabulary is ordered by raw
UTF-8 bytes. N-gram records are ordered by their word-ID tuple. Word IDs are
zero-based and contiguous. `vocabulary_count` equals `unigram_count`.

Order-specific invariants are mandatory:

- order 1 contains no bigram or trigram records;
- order 2 contains no trigram records;
- order 3 may contain all three record types.

SHA256 belongs in the external build report and manifest, not in the binary
model.

## Proposed Directory Layout

```text
tools/ngram_builder/
├── README.md
├── .gitignore
├── build_ngram.py             # full file/directory pipeline CLI
├── ngram_builder.py           # compatible legacy single-file entry point
├── cleaner.py                 # UTF-8 and Unicode normalization
├── tokenizer.py               # replaceable tokenizer interface
├── counter.py                 # deterministic unigram/bigram/trigram counts
├── probability.py             # sparse MLE log probabilities
├── ngram_format.py            # sole Python definition/compiler for v1 layout
├── report.py                  # stable manifest and build statistics
├── corpus/
│   ├── README.md              # corpus contract and preparation guidance
│   └── source_manifest.md     # source, revision, license, checksum template
└── tests/
    ├── fixtures/
    │   └── small_corpus.txt
    ├── test_cleaner.py
    ├── test_tokenizer.py
    ├── test_counter.py
    ├── test_probability.py
    ├── test_ngram_format.py
    └── test_build_ngram.py

data/language/
├── README.md                  # build/release instructions
├── .gitignore                 # ignores formal generated artifacts
├── core.ngram                 # formal build output; ignored by default
└── core.ngram.report.json     # formal build report; ignored by default
```

There is one Python implementation of the binary writer in
`ngram_format.py`. Both CLI entry points call it; they must not duplicate
packing, offset, alignment, or CRC logic.

## Corpus Contract

### Formal training input

The canonical corpus is UTF-8 text with these rules:

- one independent sentence per non-empty line;
- tokens are separated by one or more Unicode whitespace characters;
- Chinese word boundaries are supplied by the corpus producer;
- blank lines are ignored;
- files and lines never share N-gram context;
- malformed UTF-8 is a build error, not silently replaced;
- input file discovery accepts explicit files or recursively discovered `.txt`
  files under a directory;
- discovered files are processed by normalized relative path in ascending
  order;
- directory traversal does not follow symbolic links.

Example:

```text
人工 智能 正在 改变 软件 开发 方式
NianIME 是 一个 AI 输入法
```

The current runtime does not inject sentence-boundary tokens. Therefore this
stage does not add `<s>` or `</s>` to the vocabulary or statistics. Sentence
boundaries are represented by refusing to count N-grams across lines.

### Normalization

Each decoded line is processed as follows:

1. remove an initial UTF-8 BOM from the first line of a file;
2. apply Unicode NFKC normalization;
3. normalize Unicode whitespace before token splitting;
4. trim only documented sentence punctuation from token edges: `，。！？；：、,.!?;:`
   plus matching quotes and brackets;
5. discard tokens that become empty or consist only of punctuation/symbols;
6. reject remaining control characters with a file and line diagnostic;
7. preserve token case and valid technical characters such as the trailing
   symbols in `C++`, `C#`, and versioned technical terms.

The cleaner reports counts for changed, discarded, and rejected input. It does
not guess word boundaries inside a non-empty token.

### Tokenizer interface

`Tokenizer.tokenize(text) -> list[str]` is replaceable.

- `PretokenizedTokenizer` is the default and the only supported tokenizer for
  formal `core.ngram` builds. It splits normalized text on whitespace.
- `SimpleChineseTokenizer` is an optional experiment/test mode. It preserves a
  contiguous Han run as one token and preserves contiguous Latin and numeric
  runs. It does not claim word-level Chinese segmentation and is not accepted
  as the provenance for a published `core.ngram`.

## Counting, Vocabulary Selection, and Pruning

The builder supports order 1, 2, and 3. It first obtains raw normalized
sentences and unigram counts, then selects the vocabulary, then counts retained
N-grams without changing token adjacency.

The corpus reader is streaming and uses two logical passes:

1. normalize/tokenize each source line and aggregate raw unigram counts for
   vocabulary selection;
2. reopen the same deterministically ordered sources, apply the selected
   vocabulary, and aggregate retained unigram, bigram, and trigram counts.

It never retains complete sentences or a complete corpus in memory. Counting
uses a backend interface with an in-memory implementation for tests and small
corpora plus a deterministic chunked implementation for production corpora.
The chunked backend writes sorted temporary count runs under `--work-dir`,
performs a deterministic k-way merge, and removes successful-build temporary
files. It is required to produce identical final counts and bytes regardless
of the configured spill threshold. An I/O, free-space, or cleanup failure is a
clear build error; it never replaces the requested output.

```text
--work-dir PATH                default: temporary directory near output
--max-count-entries INTEGER    default: 1000000
```

`--max-count-entries` must be positive. It limits aggregate records per
in-memory count run, not the final model's vocabulary or N-gram count.

Required options:

```text
--order {1,2,3}                 default: 3
--min-unigram-count INTEGER     default: 1
--min-bigram-count INTEGER      default: 1
--min-trigram-count INTEGER     default: 1
--max-vocabulary INTEGER        default: 0 (unlimited)
```

All thresholds must be positive except `--max-vocabulary=0`, which means no
cap.

Vocabulary selection is deterministic:

1. discard words below `min-unigram-count`;
2. rank remaining words by unigram count descending;
3. break equal-frequency ties by raw UTF-8 bytes ascending;
4. retain the first `max-vocabulary` words when the cap is non-zero;
5. assign final word IDs by raw UTF-8 bytes ascending, independently of the
   selection ranking.

The runtime does not map unknown words to `<unk>`, so the builder does not add
an artificial `<unk>` token. Every selected vocabulary word receives exactly
one unigram record. Tokens outside the selected vocabulary are excluded from
the model.

For bigram and trigram counting:

- only originally adjacent tokens are eligible;
- all tokens in a record must belong to the selected vocabulary;
- an excluded token is a boundary for N-gram formation;
- the builder must not bridge the tokens on either side of an excluded token;
- min-count filters remove records only after raw retained-context counts have
  been computed.

This preserves the corpus's original adjacency and prevents vocabulary
pruning from inventing phrases.

## Probability Semantics

The compiler stores finite IEEE-754 float32 natural-log probabilities no
greater than zero:

```text
unigram: log(count(w) / retained_token_count)
bigram:  log(count(w1,w2) / count(w1))
trigram: log(count(w1,w2,w3) / count(w1,w2))
```

Bigram denominators use retained unigram occurrence counts. Trigram
denominators use the unthresholded count of the retained adjacent `(w1,w2)`
context. Applying a bigram/trigram min-count threshold does not renormalize the
remaining records.

This is a sparse MLE table, not additive smoothing. At runtime, a missing
trigram falls back to a bigram, a missing bigram falls back to a unigram, and
an OOV word receives the existing finite floor score. No backoff weight or
penalty is introduced in this stage.

## Command-line Interfaces

The full pipeline supports a single file or a corpus directory:

```powershell
python tools/ngram_builder/build_ngram.py `
  --input path/to/corpus `
  --output data/language/core.ngram `
  --order 3 `
  --min-unigram-count 2 `
  --min-bigram-count 2 `
  --min-trigram-count 2 `
  --max-vocabulary 200000
```

The existing command remains valid:

```powershell
python tools/ngram_builder/ngram_builder.py corpus.txt output.ngram --order 3
```

The compatibility entry point retains the existing positional arguments,
default order, and default no-pruning configuration. It now uses the shared
pre-tokenized normalization and compiler modules, so it does not promise
byte-for-byte equality with the pre-pipeline prototype for malformed or
unnormalized input.

The builder writes the model to a temporary file in the output directory,
validates the completed bytes, and atomically replaces the requested output on
success. A failed build must not leave a partial file at the final path.

## Determinism and Build Report

Within the same inputs, arguments, builder revision, dependency versions, and
supported build environment, two builds must produce byte-identical `.ngram`
files. Determinism comes from:

- stable input-file discovery by relative path;
- fixed normalization and tokenization rules;
- explicit vocabulary and record sorting;
- fixed little-endian packed layouts and 8-byte alignment;
- no timestamps, absolute paths, or host metadata in `.ngram`;
- float32 serialization at the compiler boundary.

Cross-platform `libm` implementations are not promised to produce identical
last-bit `log()` results in this stage. CI uses a pinned environment and a
committed small golden fixture for byte-for-byte regression checks.

The external JSON build report uses stable key ordering and records:

- builder revision/version and `.ngram` format version;
- Python version and platform;
- all effective command-line parameters;
- normalized relative input paths and SHA256 for every source file;
- input file, sentence, raw token, retained token, changed token, discarded
  token, and rejected-line counts;
- vocabulary, unigram, bigram, and trigram counts before and after pruning;
- output file size, Header CRC32, and whole-file SHA256;
- elapsed build duration.

Wall-clock timestamps and elapsed duration may vary in the report and are not
inputs to `.ngram`. Tests compare a stable report subset that excludes volatile
fields; the report writer exposes that subset directly instead of relying on an
ambiguous separate mode.

## Corpus Provenance and Release Policy

`tools/ngram_builder/corpus/source_manifest.md` documents, for every formal
source:

- source name and owner;
- upstream URL or acquisition procedure;
- immutable revision or release identifier;
- download/source-file SHA256;
- license and redistribution terms;
- allowed use and required attribution;
- preprocessing notes.

The repository may track the small test corpus and a tiny golden `.ngram`
fixture. It must not track large raw corpora. A formal `core.ngram` is committed
only after its source licenses allow redistribution and the repository's
binary-size or Git LFS/Release-asset policy is explicitly selected. Until
then, `data/language/core.ngram` and its report are ignored and the directory
README provides exact reproduction and checksum steps.

## Validation and Error Handling

The builder fails with a non-zero exit code and a precise path/line diagnostic
for malformed UTF-8, invalid arguments, no usable sentences, an empty selected
vocabulary, numeric overflow, a non-finite or positive probability, an output
path error, temporary-workspace failure, or a post-build format validation
failure.

Warnings and counters cover discarded punctuation-only tokens, normalization
changes, low-frequency removal, vocabulary-cap removal, and spill activity.
Expected corpus cleaning is not silently hidden.

Before replacing the requested output, the Python validator verifies the same
structural invariants enforced by the C++ loader: magic, version, header size,
byte order, order/count constraints, monotonic non-overlapping offsets,
alignment, file size, CRC32, vocabulary bounds/order, contiguous unigram IDs,
N-gram ID bounds/order, and finite non-positive probabilities.

## Test Strategy

Python unit and integration tests cover:

1. BOM, UTF-8, NFKC, whitespace, punctuation, and control-character handling;
2. pre-tokenized and simple tokenizer behavior;
3. sentence boundaries and prevention of cross-line N-grams;
4. unigram, bigram, and trigram counts;
5. vocabulary min-count, cap, deterministic tie-breaking, and no OOV bridging;
6. sparse MLE probability calculations and float32 constraints;
7. exact `.ngram v1` header, record sizes, offsets, alignment, counts, and CRC;
8. order 1/2/3 section invariants;
9. `vocabulary_count == unigram_count` and contiguous word IDs;
10. deterministic file discovery and repeated-build equality;
11. output stability when directory enumeration order changes;
12. successful pruning with a still-loadable model;
13. rejection of corrupted CRC, version, offsets, IDs, sorting, or probability;
14. atomic-output behavior on a failed build;
15. legacy CLI compatibility;
16. build-report hashes and statistics;
17. forced count spilling producing the same bytes as in-memory counting.

The compatibility gate is cross-language, not merely a Python re-parser:

1. the Python builder generates a model from `small_corpus.txt`;
2. a C++ test loads that exact artifact through the current `NgramLoader`;
3. `NgramModel` verifies known unigram, bigram, trigram, and fallback scores;
4. the same test loads models produced with vocabulary and N-gram pruning;
5. the existing complete C++ test suite remains green without changing
   runtime behavior.

A committed tiny golden model catches accidental binary-layout changes, while
the dynamically generated C++ smoke test prevents a stale golden file from
being the only compatibility evidence.

## Acceptance Criteria

The stage is complete when:

- the modular offline pipeline and compatibility wrapper are implemented;
- a documented small corpus builds deterministically;
- Python tests and the C++ cross-language compatibility test pass;
- the full existing C++ test suite passes;
- the generated artifact satisfies every current `NgramLoader` invariant;
- the build report identifies inputs, parameters, counts, CRC32, SHA256, size,
  and environment;
- formal corpus licensing and resource-publication rules are documented;
- no prohibited C++ runtime or binary-format file is modified.

The next stage may select and license a production corpus, tune pruning
thresholds against ranking quality and file size, publish `core.ngram`, and
only then consider runtime-visible sentence boundaries or stronger smoothing
as separately versioned work.
