# NianIME NLF v1 / THUOCL Pipeline Design

## Goal

Build an offline-only Python pipeline that imports selected THUOCL categories and the existing NianIME seed dictionary, normalizes them into NLF v1, and exports dictionaries that the unchanged C++ lexicon loader can consume.

## Constraints

- Do not modify C++ runtime files.
- Do not modify the current loader format.
- Do not modify decoder, DAG, Viterbi, pinyin splitter, or lexicon runtime architecture.
- Keep downloaded third-party sources separate from generated data.
- Do not create `ai.dict`, `english.dict`, or `user.dict`.
- All generated text files use UTF-8 with LF line endings.

## Directory Layout

```text
third_party/THUOCL/
├── README.md
├── .gitignore
└── source/                    # ignored upstream checkout

tools/nlf_builder/
├── README.md
├── requirements.txt
├── build_nlf.py
├── cleaner.py
├── pinyin_converter.py
├── exporter.py
└── tests/
    ├── test_cleaner.py
    ├── test_pinyin_converter.py
    ├── test_build_nlf.py
    └── test_exporter.py

data/generated/
├── core.nlf
├── tech.nlf
├── core.dict
├── tech.dict
└── skipped.tsv
```

## Input Mapping

| Input | Output set | Tag | Pinyin source |
|---|---|---|---|
| `data/core.dict` | core | `common` | preserve and validate existing pinyin |
| `THUOCL_diming.txt` | core | `place` | generate with `pypinyin` |
| `THUOCL_lishimingren.txt` | core | `history` | generate with `pypinyin` |
| `THUOCL_chengyu.txt` | core | `idiom` | generate with `pypinyin` |
| `THUOCL_IT.txt` | tech | `tech` | generate with `pypinyin` |

## Formats

NLF v1 is a four-column, tab-separated intermediate format:

```text
word<TAB>pinyin syllables<TAB>frequency<TAB>tag
```

Example:

```text
人工智能	ren gong zhi neng	123456	tech
```

Runtime dictionaries keep the existing whitespace format required by `load_text_dict`:

```text
word pinyin1 pinyin2 ... frequency
```

Example:

```text
人工智能 ren gong zhi neng 123456
```

## Cleaning and Pinyin Rules

- Strip surrounding whitespace and a possible UTF-8 BOM.
- Accept words composed only of CJK Unified Ideographs in the BMP ranges `U+3400–U+4DBF` and `U+4E00–U+9FFF`.
- Reject empty words, Latin-only entries, digits, punctuation, spaces inside words, and malformed/non-positive frequencies.
- Generate one lowercase ASCII pinyin syllable per Chinese character.
- Normalize `ü` to `v` so syllables stay compatible with the current ASCII pinyin path.
- A valid syllable matches `^[a-z]+$` and the syllable count must equal the Chinese character count.
- Every rejected line is written to `data/generated/skipped.tsv` with dataset, source file, line number, raw text, and reason.

## Merge and Deterministic Ordering

- Clean, merge, and deduplicate `core` and `tech` independently.
- Within each output dataset, deduplicate by exact Unicode word. The same word
  may remain once in both datasets so the category boundary is preserved.
- Keep the entry with the highest frequency.
- On equal frequency, choose the tag using stable priority: `common`, `place`, `history`, `idiom`, `tech`.
- Sort final entries by descending frequency, then word, pinyin text, and tag using Python Unicode ordering.
- Emit exactly one trailing newline and no timestamps, ensuring repeatable byte-for-byte builds from identical inputs and dependency versions.

## Download and Source Management

`third_party/THUOCL/source` is an ignored shallow checkout of the official THUOCL repository. `third_party/THUOCL/README.md` records the upstream URL, acquisition command, source revision used for the generated output, category mapping, and upstream research/teaching disclaimer. Generated files are never copied back into the upstream checkout.

## Verification

Python tests cover:

- NLF v1 field count, UTF-8 content, pinyin, integer frequency, and allowed tag validation.
- Runtime dictionary lines ending in integer frequency and containing only valid pinyin syllables between word and frequency.
- Highest-frequency duplicate selection and deterministic tie-breaking.
- Invalid word, malformed frequency, and invalid pinyin rejection with skipped-report records.

Integration verification additionally:

- Builds all four generated dictionaries twice and compares hashes for determinism.
- Loads `core.dict` and `tech.dict` with a Python validator mirroring the current C++ loader token contract.
- Compiles and runs the existing C++ test suite unchanged.
- Uses existing lexicon/trie/decoder tests plus a temporary verification invocation against representative generated words, without editing runtime code.
