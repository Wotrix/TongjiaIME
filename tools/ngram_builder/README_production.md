# general.ngram Production Training Guide

## Prerequisites

- Downloaded zhwiki dump with verified SHA256
- `data/core.dict` tokenizer dictionary
- Jieba 0.42.1, mwparserfromhell 0.6.6
- ~10 GB disk space for dump + corpus + model

## Step 1: Prepare Corpus

```powershell
python tools/ngram_builder/prepare_wiki_corpus.py     --input E:/NianCorpus/zhwiki-20260401-pages-articles-multistream.xml.bz2     --output-dir E:/NianCorpus/corpus     --source-sha256 <dump_sha256>     --dictionary data/core.dict     --max-pages 0
```

Output: `corpus/train.txt`, `corpus/holdout.txt`, `corpus/prepare.report.json`

## Step 2: Build Model

```powershell
python tools/ngram_builder/build_ngram.py     --input E:/NianCorpus/corpus     --output data/language/general.ngram     --order 3     --min-unigram-count 5     --min-bigram-count 4     --min-trigram-count 3     --max-vocabulary 200000     --max-model-entries 100000000     --max-count-entries 100000000     --work-dir E:/NianCorpus/work
```

Output: `general.ngram`, `general.ngram.report.json`

## Step 3: Evaluate

```powershell
python tools/ngram_builder/evaluate.py     --model data/language/general.ngram     --holdout E:/NianCorpus/corpus/holdout.txt     --output data/language/general.eval.json
```

## Step 4: C++ Runtime Validation

```powershell
cmake -B build -GNinja -DNIAN_BUILD_NGRAM_RUNTIME_EVAL=ON
ninja -C build nian_ngram_runtime_eval
ctest --test-dir build -R ngram-runtime-eval
```

## Step 5: Record Provenance

```json
{
  "source": "zhwiki-20260401-pages-articles-multistream.xml.bz2",
  "download_date": "<ISO 8601>",
  "sha256": "<dump sha256>",
  "license": "CC BY-SA 4.0, GFDL",
  "model_sha256": "<general.ngram sha256>",
  "perplexity": "<evaluation PPL>",
  "oov_rate": "<evaluation OOV>"
}
```

Save to `E:/NianCorpus/source_manifest.json` using the schema at
`tools/ngram_builder/source_manifest.schema.json`.
