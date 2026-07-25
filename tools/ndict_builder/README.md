# ndict Builder

Build Runtime dictionaries from normalized text dictionaries:

```powershell
python tools/ndict_builder/build_ndict.py data/dictionary/generated/core.dict data/dictionary/generated/core.ndict --type core
python tools/ndict_builder/build_ndict.py data/dictionary/generated/tech.dict data/dictionary/generated/tech.ndict --type tech
```

The builder is an Offline dependency. It deduplicates `(pinyin, word)` pairs,
keeps the largest frequency, sorts same-pinyin payloads by frequency and word,
builds a DAT, and writes a compact per-node prefix Top-K index. The index
stores at most 10 ranked descendants per DAT state, so normal
`search_prefix(..., limit <= 10)` Runtime queries do not enumerate or sort a
full subtree. The builder then writes source SHA-256 and CRC32 and verifies its
output.

It also writes an optional jianpin index from the source syllable boundaries:
`ni hao` is indexed as `nh`. The Runtime reads this index directly from the
mapped `.ndict`; jieba and text parsing are not Runtime dependencies.

Generated `.ndict` assets are not committed. Release them separately with the
source dictionary hash and builder revision. See
`data/dictionary/schema/ndict-v1.md` for the binary contract.

Run builder tests with:

```powershell
python -m unittest tools.ndict_builder.tests.test_builder
```
