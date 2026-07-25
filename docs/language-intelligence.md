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

`tools/ngram_builder/ngram_builder.py` consumes whitespace-tokenized UTF-8
sentences and writes a compatible model. Example:

```powershell
python tools/ngram_builder/ngram_builder.py corpus.txt data/core.ngram --order 3
```
