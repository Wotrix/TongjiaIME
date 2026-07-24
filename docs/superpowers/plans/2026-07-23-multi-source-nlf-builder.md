# Multi-source NLF Builder Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Extend the offline NianIME dictionary builder with Rime and Jieba adapters while preserving the existing THUOCL output and C++ runtime dictionary contract.

**Architecture:** Introduce a small `SourceEntry` model and three explicit source-reader modules. The builder owns validation, pinyin generation, output-set assignment, deterministic merging, NLF v1 writing, and runtime export. A separate merge-policy module deduplicates within each source by maximum frequency, then sums frequencies across sources without adding source metadata to NLF v1.

**Tech Stack:** Python 3, standard library, `pypinyin`, `pytest`.

## Global Constraints

- Do not modify `nian_lexicon` runtime, decoder, DAG, Viterbi, or pinyin engine.
- Do not download or pin a Rime or Jieba upstream dataset in this task.
- Keep the existing THUOCL conversion result compatible and unchanged for unchanged inputs.
- NLF v1 remains exactly `word<TAB>pinyin syllables<TAB>frequency<TAB>tag`.
- Runtime `.dict` remains exactly `word pinyin1 pinyin2 ... frequency`.
- Source metadata is limited to the offline build process, diagnostics, and statistics.
- Keep `SourceEntry` limited to `word`, `frequency`, `source`, and optional `tag`.
- Preserve the existing CLI flags and add `--sources`, Rime/Jieba path flags, and `--output` as an alias of `--output-dir`.

---

## File Structure

- Create `tools/nlf_builder/sources/common.py`: `SourceEntry` and source-reader type alias.
- Create `tools/nlf_builder/sources/rime_source.py`: Rime YAML/data parser.
- Create `tools/nlf_builder/sources/jieba_source.py`: Jieba text parser.
- Create `tools/nlf_builder/sources/thuocl_source.py`: compatible THUOCL `word<TAB>frequency` reader.
- Create `tools/nlf_builder/sources/__init__.py`: public adapter exports.
- Create `tools/nlf_builder/merge_policy.py`: same-source maximum and cross-source sum policy.
- Modify `tools/nlf_builder/build_nlf.py`: source registry, pipeline wiring, compatibility wrappers, CLI and source statistics.
- Create `tools/nlf_builder/tests/test_sources.py`: parser and malformed-row tests.
- Create `tools/nlf_builder/tests/test_merge_policy.py`: duplicate and frequency-combination tests.
- Modify `tools/nlf_builder/tests/test_build_nlf.py`: CLI, mixed-source pipeline, runtime-format tests.
- Modify `tools/nlf_builder/README.md`: adapters, path-based CLI, merge semantics and no bundled Rime/Jieba data.
- Modify `docs/development-record.md`: append an implementation record only.

### Task 1: Define and test the source adapter contracts

**Files:**
- Create: `tools/nlf_builder/sources/common.py`
- Create: `tools/nlf_builder/sources/rime_source.py`
- Create: `tools/nlf_builder/sources/jieba_source.py`
- Create: `tools/nlf_builder/sources/thuocl_source.py`
- Create: `tools/nlf_builder/sources/__init__.py`
- Test: `tools/nlf_builder/tests/test_sources.py`

**Interfaces:**
- Produces `SourceEntry(word: str, frequency: int, source: str, tag: str | None = None)`.
- Produces `read_rime(path: Path, skipped: list[SkippedRecord], default_frequency: int = 1) -> list[SourceEntry]`.
- Produces `read_jieba(path: Path, skipped: list[SkippedRecord]) -> list[SourceEntry]`.
- Produces `read_thuocl_source(path: Path, tag: str, skipped: list[SkippedRecord]) -> list[SourceEntry]`.

- [ ] **Step 1: Write the failing parser tests**

```python
def test_rime_reader_skips_yaml_and_parses_word_frequency(tmp_path):
    source = tmp_path / "luna.dict.yaml"
    source.write_text("---\nname: luna\n...\n你好\tni hao\t20\tmeta\n中文\tzhong wen\n", encoding="utf-8")
    assert read_rime(source, []) == [
        SourceEntry("你好", 20, "rime"),
        SourceEntry("中文", 1, "rime"),
    ]

def test_jieba_reader_preserves_optional_tag_and_rejects_invalid_frequency(tmp_path):
    source = tmp_path / "dict.txt"
    source.write_text("人工智能 10000 n\n坏数据 x v\n", encoding="utf-8")
    skipped = []
    assert read_jieba(source, skipped) == [SourceEntry("人工智能", 10000, "jieba", "n")]
    assert skipped[0].reason == "frequency must be a positive integer"
```

- [ ] **Step 2: Run the parser tests to verify they fail**

Run: `tools/nlf_builder/.venv/Scripts/python.exe -m pytest tools/nlf_builder/tests/test_sources.py -q`

Expected: import failure because `sources` and its reader functions do not exist.

- [ ] **Step 3: Implement the minimum adapter modules**

```python
@dataclass(frozen=True, slots=True)
class SourceEntry:
    word: str
    frequency: int
    source: str
    tag: str | None = None
```

Implement each reader with UTF-8-SIG input, deterministic line iteration, `SkippedRecord` diagnostics, and no pinyin conversion. Rime skips its YAML header and comments; it reads tab columns 1 and 3, using frequency `1` when absent. Jieba reads whitespace columns 1, 2, and optional 3. THUOCL reads exactly two tab columns.

- [ ] **Step 4: Run parser tests to verify they pass**

Run: `tools/nlf_builder/.venv/Scripts/python.exe -m pytest tools/nlf_builder/tests/test_sources.py -q`

Expected: all tests pass.

### Task 2: Define and test merge policy

**Files:**
- Create: `tools/nlf_builder/merge_policy.py`
- Test: `tools/nlf_builder/tests/test_merge_policy.py`

**Interfaces:**
- Consumes `Iterable[SourceEntry]`.
- Produces `merge_source_entries(entries: Iterable[SourceEntry]) -> list[SourceEntry]`.
- Same `(source, word)` entries retain the maximum frequency; same word across sources receives the sum of the retained source frequencies.
- Returned entries use a deterministic source-name join such as `"jieba+rime"` only for build-time statistics; no downstream NLF field changes.

- [ ] **Step 1: Write the failing merge tests**

```python
def test_merge_uses_maximum_for_duplicates_within_one_source():
    assert merge_source_entries([
        SourceEntry("中国", 10, "rime"),
        SourceEntry("中国", 30, "rime"),
    ]) == [SourceEntry("中国", 30, "rime")]

def test_merge_sums_frequencies_across_sources_and_keeps_sources():
    assert merge_source_entries([
        SourceEntry("人工智能", 50000, "rime"),
        SourceEntry("人工智能", 10000, "jieba", "n"),
        SourceEntry("人工智能", 9000, "thuocl", "tech"),
    ]) == [SourceEntry("人工智能", 69000, "jieba+rime+thuocl", "tech")]
```

- [ ] **Step 2: Run merge tests to verify they fail**

Run: `tools/nlf_builder/.venv/Scripts/python.exe -m pytest tools/nlf_builder/tests/test_merge_policy.py -q`

Expected: import failure because `merge_policy` does not exist.

- [ ] **Step 3: Implement the minimum merge policy**

Use a dictionary keyed by `(source, word)` to select the maximum frequency. Group the selected rows by word, sum the group frequencies, reject a sum above the existing uint32 maximum with `ValueError`, choose the first non-empty tag by deterministic tag priority, and join sorted source names with `+`.

- [ ] **Step 4: Run merge tests to verify they pass**

Run: `tools/nlf_builder/.venv/Scripts/python.exe -m pytest tools/nlf_builder/tests/test_merge_policy.py -q`

Expected: all tests pass.

### Task 3: Wire adapters into the compatible build pipeline and CLI

**Files:**
- Modify: `tools/nlf_builder/build_nlf.py`
- Modify: `tools/nlf_builder/tests/test_build_nlf.py`

**Interfaces:**
- Keep `read_thuocl`, `merge_entries`, and `build_dictionaries(seed_path, thuocl_source_dir, output_dir)` callable by old tests.
- Add `build_dictionaries(..., sources=("thuocl",), rime_sources=(), jieba_sources=())` with default behavior byte-compatible with the current build.
- Add `--sources` choices `thuocl`, `rime`, `jieba`; add repeatable `--rime-source` and `--jieba-source`; support `--output` as an alias.

- [ ] **Step 1: Write failing pipeline and CLI tests**

```python
def test_cli_accepts_multiple_sources_and_output_alias(tmp_path):
    args = _parse_args(["--sources", "rime", "jieba", "--rime-source", "a.yaml", "--jieba-source", "b.txt", "--output", str(tmp_path)])
    assert args.sources == ("rime", "jieba")
    assert args.output_dir == tmp_path

def test_pipeline_merges_rime_jieba_and_thuocl_without_changing_runtime_format(tmp_path):
    summary = build_dictionaries(..., sources=("thuocl", "rime", "jieba"), rime_sources=(rime,), jieba_sources=(jieba,))
    assert "人工智能 ren gong zhi neng 69000" in (output_dir / "core.dict").read_text(encoding="utf-8")
```

- [ ] **Step 2: Run the new pipeline tests to verify they fail**

Run: `tools/nlf_builder/.venv/Scripts/python.exe -m pytest tools/nlf_builder/tests/test_build_nlf.py -q`

Expected: argument and `build_dictionaries` signature failures.

- [ ] **Step 3: Implement minimal builder wiring**

Route selected input paths through the readers; retain seed/THUOCL category routing, generate pinyin only after the merge stage, assign Rime/Jieba to `core/common`, and continue emitting only `core.nlf`, `tech.nlf`, `core.dict`, `tech.dict`, and `skipped.tsv`. Validate selected sources have required explicit paths and report missing absolute paths.

- [ ] **Step 4: Run builder tests to verify they pass**

Run: `tools/nlf_builder/.venv/Scripts/python.exe -m pytest tools/nlf_builder/tests/test_build_nlf.py -q`

Expected: all tests pass; default THUOCL tests retain expected output.

### Task 4: Documentation and complete verification

**Files:**
- Modify: `tools/nlf_builder/README.md`
- Modify: `docs/development-record.md`

- [ ] **Step 1: Update the builder README**

Document the three adapters, the supported Rime/Jieba source layouts, explicit path-based CLI invocation, merge semantics, source-only metadata, and the fact that no Rime/Jieba data is downloaded or vendored.

- [ ] **Step 2: Append the development record**

Append an entry with source architecture, merge policy, compatibility guarantee, tests, and verification results. Do not replace earlier entries.

- [ ] **Step 3: Run Python and existing C++ tests**

Run:

```powershell
tools/nlf_builder/.venv/Scripts/python.exe -m pytest tools/nlf_builder/tests -q
tools/nlf_builder/.venv/Scripts/python.exe tools/nlf_builder/build_nlf.py
cmake --build build_vs --config Debug
ctest --test-dir build_vs -C Debug --output-on-failure
```

Expected: Python tests pass, the unchanged default build reports core `66,942` and tech `12,854` entries, and existing C++ tests pass.

- [ ] **Step 4: Check working-tree scope**

Run: `git status --short` from the repository root when a Git worktree is present; otherwise list only the changed planned files. Confirm no C++ runtime, decoder, DAG, Viterbi, or pinyin-engine file was changed.

## Self-Review

- Spec coverage: Tasks 1–3 implement adapter architecture, Rime/Jieba parsers, source merge policy, NLF-compatible pipeline, CLI, and tests. Task 4 documents and verifies the work.
- Placeholder scan: no deferred implementation placeholders are present; each task contains concrete APIs and test commands.
- Type consistency: all adapters return `SourceEntry`; `merge_source_entries` returns `SourceEntry`; only `build_nlf.py` converts merged entries to `NlfEntry` and performs pinyin generation.
