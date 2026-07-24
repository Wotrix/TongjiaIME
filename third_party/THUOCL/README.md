# THUOCL source management

NianIME uses selected categories from the official
[THUOCL repository](https://github.com/thunlp/THUOCL) as an offline dictionary
source. Upstream files stay in `third_party/THUOCL/source`; generated NianIME
artifacts are written to `data/generated` and are never copied manually into
runtime data.

Reproducible checkout:

```powershell
git init third_party/THUOCL/source
git -C third_party/THUOCL/source remote add origin https://github.com/thunlp/THUOCL.git
git -C third_party/THUOCL/source fetch --depth 1 origin a30ce79d895d01ab5132a5c74c29703ff7efb4cc
git -C third_party/THUOCL/source checkout --detach FETCH_HEAD
```

Pinned upstream revision:

```text
a30ce79d895d01ab5132a5c74c29703ff7efb4cc
```

The selected files are stored by upstream under `source/data/`:

Selected source mapping:

| THUOCL file | NianIME output | NLF tag |
| --- | --- | --- |
| `THUOCL_diming.txt` | `core.nlf` | `place` |
| `THUOCL_lishimingren.txt` | `core.nlf` | `history` |
| `THUOCL_chengyu.txt` | `core.nlf` | `idiom` |
| `THUOCL_IT.txt` | `tech.nlf` | `tech` |

THUOCL describes its data as intended for research and teaching and publishes
an upstream disclaimer. Review the upstream README and applicable terms before
redistributing generated datasets. This directory does not vendor or alter the
official source files.
