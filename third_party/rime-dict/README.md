# rime-dict source management

NianIME uses real Rime dictionary files from the upstream
[Iorest/rime-dict](https://github.com/Iorest/rime-dict) repository as an
optional offline source for `tools/nlf_builder`.

Upstream files stay under `third_party/rime-dict/source`. Generated NianIME
artifacts must be written by the builder to `data/generated` or a temporary
verification directory; do not manually copy processed files into runtime data.

Pinned upstream revision:

```text
a2057baecf53e5a45dfd5b72f1ec50773d8c9271
```

Reproducible checkout:

```powershell
git clone https://github.com/Iorest/rime-dict.git third_party/rime-dict/source
git -C third_party/rime-dict/source checkout --detach a2057baecf53e5a45dfd5b72f1ec50773d8c9271
```

The current integration uses all top-level `*.dict.yaml` files in the pinned
checkout, sorted by path for deterministic CLI input. At the pinned revision this
is 24 files:

```text
luna_pinyin.anime.dict.yaml
luna_pinyin.basis.dict.yaml
luna_pinyin.biaoqing.dict.yaml
luna_pinyin.chat.dict.yaml
luna_pinyin.classical.dict.yaml
luna_pinyin.cn_en.dict.yaml
luna_pinyin.computer.dict.yaml
luna_pinyin.daily.dict.yaml
luna_pinyin.diet.dict.yaml
luna_pinyin.extended.dict.yaml
luna_pinyin.game.dict.yaml
luna_pinyin.gd.dict.yaml
luna_pinyin.hanyu.dict.yaml
luna_pinyin.history.dict.yaml
luna_pinyin.idiom.dict.yaml
luna_pinyin.moba.dict.yaml
luna_pinyin.movie.dict.yaml
luna_pinyin.music.dict.yaml
luna_pinyin.name.dict.yaml
luna_pinyin.net.dict.yaml
luna_pinyin.poetry.dict.yaml
luna_pinyin.practical.dict.yaml
luna_pinyin.sougou.dict.yaml
luna_pinyin.website.dict.yaml
```

Rime rows are parsed by `tools/nlf_builder/sources/rime_source.py`. The adapter
skips the YAML header, comments, and blank lines; it accepts both
`word<TAB>code<TAB>frequency` and real two-column numeric rows such as
`word<TAB>frequency`. Rime source entries are currently routed to `core.nlf` with
NLF tag `common`.