# NianIME language-model resources

`core.ngram` is the planned production resource for the existing v0.3
`NgramLoader`/`NgramModel` runtime. It is generated offline and is not currently
committed.

Prepare a licensed, pre-tokenized corpus as documented in
`tools/ngram_builder/corpus/README.md`, then run:

```powershell
python tools/ngram_builder/build_ngram.py `
  --input path/to/pretokenized-corpus `
  --output data/language/core.ngram `
  --order 3
```

The command also creates `core.ngram.report.json`. Verify the report's source and
whole-file SHA256 values before publishing. The binary is compatible with
`.ngram v1`; SHA256 is not embedded in the file.

Both generated files remain ignored until all corpus licenses permit model
redistribution and the project chooses a binary Release/Git LFS policy.
