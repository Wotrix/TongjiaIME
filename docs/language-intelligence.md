# NianIME v0.3 Language Intelligence

`LanguageModelManager` owns the platform-provided read-only resource and keeps
the `.ngram` mapping alive. `NgramModel` stores only validated pointers into
that mapping, resolves vocabulary with binary search, and scores each token
with trigram, bigram, unigram, then a finite floor fallback.

The binary format is little-endian and consists of a 112-byte header, sorted
UTF-8 vocabulary records and blob, then sorted fixed-width unigram, bigram and
trigram records. Header offsets and sizes, record ordering, word IDs,
probabilities and CRC32 are validated before a view is exposed.

`CandidateRanker` receives the decoder path's lexical tokens. It combines its
existing frequency/path/user scores with `RankingWeights::language * average
log_probability`; higher scores rank first and equal scores retain input order.
Without a loaded model, all old ranking behaviour remains unchanged.

Sessions retain the two most recently committed candidates and pass them as
`LanguageContext` to the next Pipeline call, so the first decoded word can use
the prior bigram/trigram context.

## Offline resource pipeline

`tools/ngram_builder/build_ngram.py` is the formal corpus-to-resource entry point.
It consumes strict UTF-8, one sentence per line, with tokens already separated by
whitespace. The formal path never guesses Chinese word boundaries. The optional
`simple` tokenizer is only a conservative fallback for experiments.

The build performs normalization, deterministic sparse unigram/bigram/trigram
counting, vocabulary and minimum-count pruning, float32 natural-log MLE
probability calculation, and compilation into the existing `.ngram v1` layout.
Large count maps spill into sorted temporary runs and merge deterministically. A
separate per-section final-entry ceiling prevents the merge result from growing
without bound; the final sparse tables still reside in memory for compilation.

```powershell
python tools/ngram_builder/build_ngram.py `
  --input path/to/pretokenized-corpus `
  --output data/language/core.ngram `
  --order 3 `
  --min-unigram-count 2 `
  --min-bigram-count 2 `
  --min-trigram-count 2 `
  --max-vocabulary 200000
```

The legacy positional command remains a thin wrapper around the same pipeline:

```powershell
python tools/ngram_builder/ngram_builder.py corpus.txt output.ngram --order 3
```

## Reproducibility and compatibility

Input paths, vocabulary, and N-gram records are sorted by UTF-8 byte order. The
same corpus and parameters produce byte-identical model data, including when the
counter spills to disk. The external report records source SHA256 values, build
parameters, builder source fingerprint, counts before and after pruning, spill
activity, Header CRC32, whole-file SHA256, size, Python version, platform, and
elapsed time. Strict corpus errors abort rather than being skipped, so successful
reports have `rejected_lines: 0`. SHA256 is not embedded in `.ngram v1`.

The committed synthetic golden model is 528 bytes with 9 vocabulary/unigram,
6 bigram, and 4 trigram records. CMake also invokes the Python builder for both
unpruned and vocabulary/min-count-pruned fixtures, then loads those exact artifacts
through the unchanged C++ `NgramLoader` and `NgramModel`, preventing format drift
between the two sides.

## Production resource status

`data/language/core.ngram` is the intended production resource but is not
committed yet. Production corpora must be licensed, pre-tokenized, documented in
`tools/ngram_builder/corpus/source_manifest.md`, and reviewed for derivative-model
redistribution. The model and report remain ignored until the project chooses an
approved Release or Git LFS publication policy.
