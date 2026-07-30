# NianIME Language Model

NianIME currently trains and loads the `.ngram v1` sparse trigram format with
mmap-based runtime queries. The local deployment resource is
`data/language/nian.nrgm`; production `.nrgm` binaries are intentionally excluded
from Git and are supplied through Release / controlled artifact channels. The
`nian.nrgm` ranking integration described below is an extension boundary, not a
current Unified Ranking runtime dependency.

## Current `.ngram` Pipeline

```text
Wikipedia dump
  -> prepare_wiki_corpus.py (clean, tokenize, deduplicate, split)
  -> build_ngram.py (count, MLE probability, compile .ngram)
  -> production `.nrgm` artifact (not tracked by Git)
  -> tools/deploy_model.ps1
  -> data/language/nian.nrgm
  -> C++ NgramLoader (mmap; unigram/bigram/trigram queries)
  -> legacy ILanguageModel adapter when CandidateRanker receives one
```

The `.ngram` format has a fixed header, vocabulary, unigram, bigram, and trigram
sections. Sections are eight-byte aligned for direct mmap access. Query fallback
is trigram -> bigram -> unigram -> floor(`-20.0`); OOV words receive the floor
value in the legacy model API.

## Unified Ranking Boundary

```text
Candidate or ExpressionCandidate
  -> FeatureExtractor
  -> RankingFeature (six positive [0,1] values)
  -> UnifiedRanker (the only final score formula)
  -> CandidateRanker or ExpressionRanker compatibility facade
  -> stable ordered result
```

The six Features are Dictionary, User, Position, Language Model, Expression,
and Context. `UnifiedRanker` only sanitizes and combines these Features; it does
not load models or perform model I/O. The current legacy `ILanguageModel` adapter
converts finite non-positive log probabilities with `exp(log_probability)` so
existing preference direction is preserved as a bounded positive Feature.

## Future `nian.nrgm` Runtime Procedure

1. `NrgmLanguageModelFeatureProvider` is runtime-owned and holds a loaded
   `nian.nrgm` runtime; `UnifiedRanker` performs no model I/O.
2. `score(LanguageContext, candidate_words)` queries raw model evidence and
   calibrates it to a finite positive `[0,1]` value.
3. A missing model, OOV-only evidence, or invalid numeric output returns `0.0`.
4. Inject the Provider non-owningly into `FeatureExtractor`; Decoder,
   ExpressionProvider, `.ndict`, word loading, `RankingFeature`, and
   `UnifiedRanker` do not change.
5. `RankingConfig::language_model_weight` alone enables, reduces, or disables
   LM influence. A future Context Provider follows the same pattern for
   `context_score` and `context_weight`.

All Provider pointers in `FeatureExtractor` are non-owning: the runtime owner
must outlive the extractor. With no injected provider, Language Model and
Context Features are `0.0`, regardless of a nonzero language-model weight.

## Training and Verification

```powershell
python tools/ngram_builder/prepare_wiki_corpus.py --input <dump.bz2> --output-dir <corpus> --sha256 <SHA>
python tools/ngram_builder/build_ngram.py --input <corpus> --output <model.ngram> --order 3 --min-unigram 5 --min-bigram 4 --min-trigram 3 --max-vocab 200000
python tools/ngram_builder/evaluate.py --model <model.ngram> --holdout <corpus/holdout.txt>
```

| Tool | Purpose |
|---|---|
| `pyngram/format.py` | `.ngram` format reader/writer |
| `pyngram/runtime.py` | Python runtime query API |
| `tools/ngram_builder/build_ngram.py` | Training pipeline CLI |
| `tools/ngram_builder/evaluate.py` | Perplexity and OOV evaluation |
| `nian_ngram_runtime_eval` | C++ load and ranking verification |
