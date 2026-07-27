# Corpus preparation

Formal NianIME language-model input is strict UTF-8 sentence text:

- one sentence per line;
- tokens separated by whitespace;
- Chinese word boundaries supplied by an upstream, versioned tokenizer or a
  licensed pre-tokenized source;
- no binary files, malformed UTF-8, or embedded control characters;
- no implicit cross-line N-grams.

Example:

```text
人工 智能 正在 改变 软件 开发 方式
NianIME 是 一个 AI 输入法
```

Place local production sources under `corpus/source/`; that directory is ignored.
Do not copy a corpus into the repository unless its license explicitly permits
redistribution. Record every source and preprocessing decision in
`source_manifest.md` before a formal build.

The built-in `simple` tokenizer is a conservative experiment fallback and is not
an approved replacement for a documented Chinese word segmenter in a formal
`core.ngram` build.
