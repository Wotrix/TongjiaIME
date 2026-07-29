# NianIME Language Model Release Strategy

## Current: core50k.ngram

core50k.ngram is an experimental model. It proves the training pipeline
works and provides a reference for C++ Runtime validation, but it is not
a production release.

## Production: general.ngram

The formal model will be named general.ngram and trained on the full
Chinese Wikipedia corpus (~1.4 million pages, ~2 billion tokens).

### Production Pipeline

1. Prepare full Wikipedia dump
2. Run prepare_wiki_corpus.py with --max-pages 0 (all pages)
3. Run build_ngram.py with pilot-selected thresholds
4. Run evaluator and C++ runtime tool
5. Verify byte reproducibility
6. Sign and release as Git LFS or GitHub Release asset

### Threshold Recommendation (from pilot)

- unigram: 5
- bigram: 4
- trigram: 3
- vocabulary: 200,000

Estimated model size: 200-300 MB

### Binary File Policy

- Do NOT commit model binaries to plain Git history (bloats repo)
- Use Git LFS for tracked binary files
- Or use GitHub Releases for downloadable assets
- Keep build tools, documentation, and test fixtures in version control
- Store training corpus and intermediate files outside Git
