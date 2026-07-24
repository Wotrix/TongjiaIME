# NianIME NLF v1 / THUOCL Pipeline Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build a deterministic offline Python dictionary pipeline that converts the selected THUOCL files and `data/core.dict` into NLF v1 and unchanged-loader-compatible runtime dictionaries.

**Architecture:** `cleaner.py` owns validation and skipped records, `pinyin_converter.py` owns Chinese-to-ASCII-pinyin conversion, `build_nlf.py` parses and merges sources into canonical NLF v1, and `exporter.py` strictly converts NLF v1 to runtime `.dict`. Downloaded THUOCL data remains in an ignored `third_party/THUOCL/source` checkout while reproducible generated artifacts live under `data/generated`.

**Tech Stack:** Python 3.10+, `pypinyin`, `pytest`, existing CMake/MSVC C++ tests.

## Global Constraints

- Do not modify any C++ runtime file or loader format.
- Runtime output remains `word pinyin1 pinyin2 ... frequency`.
- NLF v1 remains `word<TAB>pinyin syllables<TAB>frequency<TAB>tag`.
- Do not create `ai.dict`, `english.dict`, or `user.dict`.
- Generated text is deterministic UTF-8 with LF endings.

---

### Task 1: Source management and test scaffolding

**Files:**
- Create: `third_party/THUOCL/README.md`
- Create: `third_party/THUOCL/.gitignore`
- Create: `tools/nlf_builder/requirements.txt`
- Create: `tools/nlf_builder/tests/conftest.py`

**Interfaces:**
- Consumes: official THUOCL Git repository.
- Produces: ignored `third_party/THUOCL/source` checkout and importable builder modules in tests.

- [ ] Create source-management documentation with the exact clone command, category mapping, source revision field, and upstream disclaimer.
- [ ] Add `source/` to `third_party/THUOCL/.gitignore`.
- [ ] Add compatible `pypinyin` and `pytest` versions to `requirements.txt`.
- [ ] Add `conftest.py` that prepends `tools/nlf_builder` to `sys.path`.
- [ ] Install requirements and run `python -m pytest tools/nlf_builder/tests -q`; expected result is collection success with zero tests before test files are added.

### Task 2: Cleaner and pinyin converter

**Files:**
- Create: `tools/nlf_builder/tests/test_cleaner.py`
- Create: `tools/nlf_builder/tests/test_pinyin_converter.py`
- Create: `tools/nlf_builder/cleaner.py`
- Create: `tools/nlf_builder/pinyin_converter.py`

**Interfaces:**
- Produces: `is_chinese_word(word: str) -> bool`, `is_valid_pinyin(syllables: Sequence[str], expected_count: int) -> bool`, `parse_positive_frequency(value: str) -> int | None`, `SkippedRecord`, `to_pinyin_syllables(word: str) -> tuple[str, ...]`.

- [ ] Write failing tests asserting Chinese-only acceptance, Latin/digit/punctuation rejection, positive frequency parsing, ASCII lowercase pinyin validation, `中国 -> ("zhong", "guo")`, and `女 -> ("nv",)`.
- [ ] Run `python -m pytest tools/nlf_builder/tests/test_cleaner.py tools/nlf_builder/tests/test_pinyin_converter.py -q`; expected result is import failure because modules do not exist.
- [ ] Implement regex-based cleaner functions and immutable `SkippedRecord` serialization.
- [ ] Implement `pypinyin.lazy_pinyin(..., style=Style.NORMAL, strict=True)` conversion with lowercase and `ü/u:` to `v` normalization.
- [ ] Re-run the two test modules; expected result is all tests passing.

### Task 3: NLF builder, merging, and skipped reports

**Files:**
- Create: `tools/nlf_builder/tests/test_build_nlf.py`
- Create: `tools/nlf_builder/build_nlf.py`

**Interfaces:**
- Consumes: `data/core.dict`, selected THUOCL TSV files, cleaner functions, pinyin converter.
- Produces: `NlfEntry`, `read_core_seed`, `read_thuocl`, `merge_entries`, `write_nlf`, `build_dictionaries`, and CLI `main`.

- [ ] Write failing tests with temporary seed/THUOCL fixtures asserting four NLF fields, tag mapping, highest-frequency duplicate selection, stable equal-frequency tag priority, deterministic ordering, and skipped records for invalid lines.
- [ ] Run `python -m pytest tools/nlf_builder/tests/test_build_nlf.py -q`; expected result is import failure or missing API failures.
- [ ] Implement `NlfEntry` as an immutable dataclass and strict parsers for current runtime seed lines and THUOCL tab-separated lines.
- [ ] Implement merge priority `common < place < history < idiom < tech`, descending-frequency deterministic sorting, UTF-8/LF NLF writing, and `skipped.tsv` writing.
- [ ] Implement CLI defaults resolved from the repository root and explicit errors listing missing source files.
- [ ] Re-run `test_build_nlf.py`; expected result is all tests passing.

### Task 4: Runtime exporter

**Files:**
- Create: `tools/nlf_builder/tests/test_exporter.py`
- Create: `tools/nlf_builder/exporter.py`

**Interfaces:**
- Consumes: strict NLF v1 files.
- Produces: `parse_nlf_line`, `export_runtime`, and loader-contract validation helpers.

- [ ] Write failing tests asserting valid four-column parsing, rejection of malformed tags/frequencies/pinyin, exact runtime line output, and compatibility with the current loader token contract.
- [ ] Run `python -m pytest tools/nlf_builder/tests/test_exporter.py -q`; expected result is import failure because `exporter.py` does not exist.
- [ ] Implement strict NLF parsing and runtime export that removes only the tag and preserves normalized pinyin/frequency.
- [ ] Make `build_nlf.py` call the exporter after writing `core.nlf` and `tech.nlf`.
- [ ] Re-run all Python tests; expected result is all tests passing.

### Task 5: Documentation, real generation, and integration verification

**Files:**
- Create: `tools/nlf_builder/README.md`
- Generate: `data/generated/core.nlf`
- Generate: `data/generated/tech.nlf`
- Generate: `data/generated/core.dict`
- Generate: `data/generated/tech.dict`
- Generate: `data/generated/skipped.tsv`
- Modify: `third_party/THUOCL/README.md` only to record the downloaded revision.

**Interfaces:**
- Consumes: completed builder and official THUOCL checkout.
- Produces: documented, reproducible dictionary artifacts and verification evidence.

- [ ] Download the official THUOCL repository into `third_party/THUOCL/source` and record `git rev-parse HEAD` in the source README.
- [ ] Run `python tools/nlf_builder/build_nlf.py`; expected result is the four requested dictionaries plus `skipped.tsv`.
- [ ] Run the builder a second time, compare SHA-256 hashes of all generated files, and require exact equality.
- [ ] Run `python -m pytest tools/nlf_builder/tests -q`; expected result is all tests passing.
- [ ] Build and run the existing C++ suite with CMake/CTest; expected result is zero failures without any C++ source changes.
- [ ] Validate representative generated entries by loading runtime dictionaries through the existing loader contract and inserting/querying them in the existing lexicon integration path.
- [ ] Document setup, source mapping, commands, formats, filtering policy, skipped report, reproducibility, future reserved dictionaries, and upstream licensing/disclaimer in `tools/nlf_builder/README.md`.

