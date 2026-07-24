# Jieba source management

NianIME supports Jieba dictionaries as an optional offline source for
`tools/nlf_builder`.

Expected source layout:

```text
third_party/jieba/
  README.md
  source/
    jieba/
      dict.txt
```

Pinned upstream repository:

```text
https://github.com/fxsjy/jieba
```

Pinned upstream revision selected for this integration:

```text
67fa2e36e72f69d9134b8a1037b83fbb070b9775
```

Reproducible checkout:

```powershell
git clone https://github.com/fxsjy/jieba.git third_party/jieba/source
git -C third_party/jieba/source checkout --detach 67fa2e36e72f69d9134b8a1037b83fbb070b9775
```

The builder expects the real Jieba dictionary file at:

```text
third_party/jieba/source/jieba/dict.txt
```

Jieba rows use:

```text
word frequency [tag]
```

The optional POS tag is parsed as source metadata only. It is not written to NLF
v1 because NLF remains exactly four columns: `word`, `pinyin`, `frequency`, and
`tag`.

The real upstream `dict.txt` is present in the pinned sparse checkout. Its Git
blob hash is:

```text
fc6075f64943e1861c420db4da38063de9d8afc5
```

Run `git -C third_party/jieba/source status --short` to confirm the sparse
checkout is clean before rebuilding generated dictionaries.
