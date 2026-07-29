# general.ngram Pre-Flight Checklist

Run ALL of these before starting full Wikipedia training.

## Model Validation

- [ ] C++ evaluator compiled successfully
- [ ] CTest passes (ngram-runtime-eval)
- [ ] core50k.ngram loads via NgramLoader (mmap)
- [ ] Python vs C++ score consistency verified
- [ ] Ranking benchmark shows Top-K improvement with LM

These must all pass before general.ngram training begins.
If any fail, fix the validation pipeline first.

## Data Provenance

- [ ] zhwiki-20260401-pages-articles-multistream.xml.bz2 downloaded
- [ ] SHA256 verified against official dump index
- [ ] License recorded: CC BY-SA 4.0, GFDL
- [ ] Attribution: Wikimedia Foundation
- [ ] Dump URL and snapshot date recorded in source manifest

## Training Parameters

Record these before training:

- [ ] Order: 3
- [ ] min_unigram_count: 5
- [ ] min_bigram_count: 4
- [ ] min_trigram_count: 3
- [ ] max_vocabulary: 200,000
- [ ] max_model_entries: 50,000,000
- [ ] max_count_entries: 50,000,000
- [ ] tokenizer: Jieba (HMM off) + core.dict
- [ ] input: pre-tokenized (whitespace-separated)

Adjust parameters if core50k.ngram evaluation shows need.

## Training

```powershell
python prepare_wiki_corpus.py --input dump.bz2 --output-dir corpus --sha256 <SHA> --max-pages 0
python build_ngram.py --input corpus --output general.ngram --order 3 --min-unigram 5 --min-bigram 4 --min-trigram 3 --max-vocab 200000
python evaluate.py --model general.ngram --holdout corpus/holdout.txt --output eval.json
```

## Release

- [ ] general.ngram passes all validation gates
- [ ] Model excluded from .gitignore if tracking with Git LFS
- [ ] Or uploaded as GitHub Release asset (not committed to Git history)
- [ ] Evaluation report and training parameters committed
- [ ] Source manifest updated with full provenance

## Gate Decision

Proceed to production training ONLY after all checkboxes above are checked.
