# NianIME offline dictionary builder

`nlf_builder` converts selected external word lists and the existing NianIME
seed dictionary into deterministic NLF v1 files, then exports those files to the
unchanged C++ loader format. It is an offline build tool: no C++ runtime source,
decoder, DAG, Viterbi, pinyin splitter, or lexicon architecture is involved.

## Directory layout

```text
third_party/THUOCL/
  README.md
  source/
    data/
      THUOCL_diming.txt
      THUOCL_lishimingren.txt
      THUOCL_chengyu.txt
      THUOCL_IT.txt
third_party/rime-dict/
  README.md
  source/                 # pinned Iorest/rime-dict checkout
    *.dict.yaml
third_party/jieba/
  README.md
  source/                 # pinned fxsjy/jieba checkout
    jieba/dict.txt
tools/nlf_builder/
  sources/
    common.py
    rime_source.py
    jieba_source.py
    thuocl_source.py
  merge_policy.py
  cleaner.py
  pinyin_converter.py
  build_nlf.py
  exporter.py
  requirements.txt
  tests/
data/generated/
  core.nlf
  tech.nlf
  core.dict
  tech.dict
  skipped.tsv
```

Original THUOCL files remain separate from generated files. See
`third_party/THUOCL/README.md` for the pinned upstream revision, checkout
commands, and the upstream research/teaching disclaimer.

## Setup

From the repository root:

```powershell
python -m venv tools/nlf_builder/.venv
tools/nlf_builder/.venv/Scripts/python.exe -m pip install -r tools/nlf_builder/requirements.txt
git init third_party/THUOCL/source
git -C third_party/THUOCL/source remote add origin https://github.com/thunlp/THUOCL.git
git -C third_party/THUOCL/source fetch --depth 1 origin a30ce79d895d01ab5132a5c74c29703ff7efb4cc
git -C third_party/THUOCL/source checkout --detach FETCH_HEAD
```

On POSIX systems, use `tools/nlf_builder/.venv/bin/python` instead of the
Windows executable path.

## Source mapping

| Input | Output set | NLF tag |
| --- | --- | --- |
| `data/core.dict` | core | `common` |
| `THUOCL_diming.txt` | core | `place` |
| `THUOCL_lishimingren.txt` | core | `history` |
| `THUOCL_chengyu.txt` | core | `idiom` |
| `THUOCL_IT.txt` | tech | `tech` |

THUOCL input uses `word<TAB>frequency`. The current `data/core.dict` seed is
read using the existing runtime token layout and retains its supplied pinyin.

Rime and Jieba remain optional, path-based inputs. Reproducible upstream
revisions and expected checkout paths are documented in
`third_party/rime-dict/README.md` and `third_party/jieba/README.md`. The current
Rime integration uses all 24 top-level `*.dict.yaml` files from the pinned
checkout. Jieba uses `third_party/jieba/source/jieba/dict.txt`.

Supported Rime data rows are tab-separated:

```text
word<TAB>code<TAB>frequency<TAB>optional metadata
```

The YAML header, blank lines, and comments are ignored. The code and extra
metadata are not used for NianIME pinyin; the existing offline pinyin converter
generates a consistent output. Three-column rows preserve the third-column
frequency. Real two-column `word<TAB>frequency` rows preserve their numeric
second column; non-numeric two-column code rows use frequency `1`.

Supported Jieba rows are whitespace-separated:

```text
word frequency [tag]
```

The optional Jieba tag is parsed as source metadata. Rime and Jieba entries are
currently assigned to the `core` output with NLF tag `common`; they do not
change the independently generated THUOCL `tech` output.

## Formats

NLF v1 is the canonical intermediate format. Each UTF-8/LF row has exactly four
tab-separated columns:

```text
word<TAB>pinyin syllables<TAB>frequency<TAB>tag
```

Example:

```text
人工智能\tren gong zhi neng\t90000\ttech
```

Runtime dictionaries deliberately keep the current C++ loader contract:

```text
word pinyin1 pinyin2 ... frequency
```

`exporter.py` validates NLF v1 and removes only the tag column. NLF files must
not be passed directly to the C++ loader.

## Cleaning and merging

- Words must contain only characters in Unicode CJK Extension A
  (`U+3400-U+4DBF`) or the CJK Unified Ideographs block (`U+4E00-U+9FFF`).
- Frequency must be a decimal positive integer.
- Generated pinyin is tone-free lowercase ASCII, one syllable per Chinese
  character, separated by one space. `ü` and `u:` normalize to `v`.
- Existing seed pinyin is retained only when it satisfies the same contract.
- The existing seed + THUOCL baseline remains compatible: entries are
  deduplicated by word within each output set, the highest frequency wins, and
  equal frequencies use stable tag priority.
- Optional multi-source merging is implemented in `merge_policy.py`. Duplicate
  rows from the same source keep that source's highest frequency; retained
  frequencies from different sources are summed. A combined value above the
  current unsigned 32-bit loader limit is rejected.
  When Rime or Jieba is selected, the policy receives the uncollapsed seed and
  THUOCL rows, so duplicates spanning seed, THUOCL, Rime, and Jieba contribute
  once per source before the cross-source sum.
- Source names stay in the build-time `SourceEntry` objects and summary counts.
  They are not written as an NLF fifth column or a runtime token.
- The `core` and `tech` sets are cleaned, merged, and deduplicated
  independently. The same word may remain once in each set so category
  boundaries are preserved.
- Output order is frequency descending, then word, pinyin, and tag ascending.
- Files use UTF-8, LF, a fixed trailing newline, and no timestamp, so identical
  inputs and dependency versions produce identical bytes.

Rejected rows are written to `data/generated/skipped.tsv` with columns:

```text
dataset<TAB>source<TAB>line<TAB>raw<TAB>reason
```

## Build and test

```powershell
tools/nlf_builder/.venv/Scripts/python.exe tools/nlf_builder/build_nlf.py
tools/nlf_builder/.venv/Scripts/python.exe -m pytest tools/nlf_builder/tests -q
```

Optional CLI arguments:

```text
--seed PATH
--sources {rime,jieba,thuocl} [{rime,jieba,thuocl} ...]
--thuocl-source DIRECTORY
--rime-source FILE          (repeatable)
--jieba-source FILE         (repeatable)
--output-dir DIRECTORY      (--output is an alias)
```

The existing default command still builds only the seed + THUOCL baseline:

```powershell
tools/nlf_builder/.venv/Scripts/python.exe tools/nlf_builder/build_nlf.py
```

Example full build using the pinned third-party checkouts:

```powershell
$rimeFiles = Get-ChildItem third_party/rime-dict/source -Filter *.dict.yaml |
  Sort-Object FullName

$builderArgs = @(
  "tools/nlf_builder/build_nlf.py",
  "--sources", "thuocl", "rime", "jieba",
  "--jieba-source", "third_party/jieba/source/jieba/dict.txt",
  "--output", "data/generated"
)
foreach ($file in $rimeFiles) {
  $builderArgs += "--rime-source"
  $builderArgs += $file.FullName
}

tools/nlf_builder/.venv/Scripts/python.exe @builderArgs
```

Selecting `rime` or `jieba` without its corresponding input path is an error.
The seed dictionary remains the base `common` source in every build.

The default THUOCL directory is
`third_party/THUOCL/source/data`. Missing input diagnostics list every expected
absolute path.

## Future extensions

The names `ai.dict`, `english.dict`, and `user.dict` are reserved for possible
future pipelines. This builder does not create them.
