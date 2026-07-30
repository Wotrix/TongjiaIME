# NianIME Dictionary Storage Structure

## Directory Layout

```
data/dictionary/
├── sources/                 # Original data sources (future: ECDICT CSV, THUOCL, etc.)
│
├── generated/               # Build intermediates
│   ├── core.dict            #   Pre-ndict dictionary text
│   ├── tech.dict
│   ├── en.dict
│   ├── core.nlf             #   Nian Lexicon Format (merged source)
│   ├── tech.nlf
│   └── skipped.tsv          #   Words filtered during build
│
├── runtime/                 # NianIME runtime dictionaries
│   ├── core.ndict           #   DAT Trie binary format
│   ├── tech.ndict
│   ├── en.ndict
│   ├── brand.ndict
│   ├── place.ndict
│   └── internet.ndict
│
├── schema/                  # Format specifications
│   └── ndict-v1.md
│
└── README.md
```

## Layer Responsibilities

| Layer | Purpose | File Types | Loaded by Runtime? |
|-------|---------|-----------|-------------------|
| `sources/` | Raw input data | CSV, TXT, external downloads | No |
| `generated/` | Build intermediates | `.dict`, `.nlf`, `.tsv` | No |
| `runtime/` | Production dictionaries | `.ndict` | **Yes** |

## Build Pipeline

```
Sources (ECDICT, THUOCL, jieba, Rime, custom)
    │
    ▼
nlf_builder / ecdict_source.py
    │
    ▼
generated/*.dict + generated/*.nlf
    │
    ▼
ndict_builder (build_ndict.py)
    │
    ▼
runtime/*.ndict
    │
    ▼
NianIME Runtime (StaticDictionary, CandidateGenerator)
```

## Migration Notes (v0.3.2)

- `.ndict` files moved from `generated/` to `runtime/`
- `.dict`, `.nlf`, `.tsv` remain in `generated/`
- `sources/` created (empty, for future use)
- All Python references updated (`dictionary/generated/*.ndict` -> `dictionary/runtime/*.ndict`)
- C++ code uses `IResourceProvider` — no hardcoded paths

## Future Expansion

The three-layer structure supports these planned additions without further migration:

- `sources/` -> user dictionary CSV, emoji dataset, kaomoji corpus, AI-generated word lists
- `generated/` -> user.dict, emoji.dict, kaomoji.dict
- `runtime/` -> user.ndict, emoji.ndict, kaomoji.ndict
