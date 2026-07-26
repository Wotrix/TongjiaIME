# Reproducible N-gram Resource Pipeline Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build a deterministic, scalable offline corpus pipeline that emits `.ngram v1` files loadable by the unchanged NianIME C++ runtime.

**Architecture:** Split normalization, tokenization, counting, pruning/probability calculation, binary compilation, reporting, and CLI orchestration into focused Python modules. Preserve the old positional CLI through a wrapper, generate formal artifacts atomically, and make CMake generate a small builder-produced model that the existing C++ `NgramLoader` loads during tests.

**Tech Stack:** Python 3 standard library (`argparse`, `collections`, `dataclasses`, `hashlib`, `heapq`, `json`, `math`, `os`, `pathlib`, `struct`, `tempfile`, `unicodedata`, `zlib`), pytest, CMake 3.25+, C++17.

## Global Constraints

- Do not modify `src/input`, Engine, Dictionary, CandidateGenerator, Decoder, DAG/Viterbi, DAT Trie, `.ndict`, or `.ngram v1` layouts.
- Emit magic `NIANGRM\0`, version 1, little-endian packed records, 8-byte section alignment, and Header CRC32 over bytes after the 112-byte header.
- Formal training input is strict UTF-8, one whitespace-tokenized sentence per line; do not emit `<s>`, `</s>`, or `<unk>`.
- Use sparse MLE natural-log float32 probabilities and the existing runtime fallback; do not add smoothing or backoff weights.
- Vocabulary and N-gram ordering use raw UTF-8 byte order and word-ID tuples.
- Use only the Python standard library at runtime for the builder.
- Keep `data/language/core.ngram` and its report ignored until licensing and release-asset policy are approved.
- Execute implementation on branch `feat/v0.3-ngram-resource-pipeline`; merge it from the primary worktree at `E:/Development projects/Nian/nian-ime`, where `main` remains checked out.

---

### Task 1: Package skeleton, cleaner, and tokenizer

**Files:**
- Create: `tools/ngram_builder/__init__.py`
- Create: `tools/ngram_builder/cleaner.py`
- Create: `tools/ngram_builder/tokenizer.py`
- Create: `tools/ngram_builder/tests/conftest.py`
- Create: `tools/ngram_builder/tests/test_cleaner.py`
- Create: `tools/ngram_builder/tests/test_tokenizer.py`
- Modify: `.gitignore`

**Interfaces:**
- Produces: `CleanResult(text: str, changed: bool, discarded_tokens: int)`, `clean_line(text: str) -> CleanResult`, `PretokenizedTokenizer.tokenize(text: str) -> list[str]`, `SimpleChineseTokenizer.tokenize(text: str) -> list[str]`.

- [ ] **Step 1: Add failing cleaner/tokenizer tests**

```python
assert clean_line("ＡＩ 人工，").text == "AI 人工"
assert PretokenizedTokenizer().tokenize("人工  智能") == ["人工", "智能"]
assert SimpleChineseTokenizer().tokenize("NianIME是AI输入法2026") == ["NianIME", "是", "AI", "输入法", "2026"]
```

- [ ] **Step 2: Verify the tests fail**

Run: `python -m pytest tools/ngram_builder/tests/test_cleaner.py tools/ngram_builder/tests/test_tokenizer.py -q`
Expected: FAIL because the new modules do not exist.

- [ ] **Step 3: Implement strict normalization and tokenizer classes**

```python
@dataclass(frozen=True)
class CleanResult:
    text: str
    changed: bool
    discarded_tokens: int

class Tokenizer(Protocol):
    def tokenize(self, text: str) -> list[str]: ...
```

Use NFKC, Unicode whitespace splitting, a fixed sentence-punctuation edge set, explicit control-character rejection, and run classification for Han/Latin/digits in the simple tokenizer. Preserve `C++`, `C#`, hyphens, and case.

- [ ] **Step 4: Run the focused tests**

Run: `python -m pytest tools/ngram_builder/tests/test_cleaner.py tools/ngram_builder/tests/test_tokenizer.py -q`
Expected: PASS.

- [ ] **Step 5: Commit**

```powershell
git add .gitignore tools/ngram_builder
git commit -m "feat: add ngram corpus normalization"
```

### Task 2: Deterministic corpus discovery and count backends

**Files:**
- Create: `tools/ngram_builder/counter.py`
- Create: `tools/ngram_builder/tests/test_counter.py`
- Create: `tools/ngram_builder/tests/fixtures/small_corpus.txt`

**Interfaces:**
- Consumes: `Tokenizer.tokenize` and `clean_line`.
- Produces: `discover_inputs(path: Path) -> list[Path]`, `iter_sentences(paths, root, tokenizer) -> Iterator[list[str]]`, `CountSet(unigram, bigram, trigram, sentence_count, token_count)`, `count_corpus(..., order, selected_vocabulary=None, max_count_entries=1_000_000, work_dir=None) -> CountSet`.

- [ ] **Step 1: Add failing discovery/count tests**

```python
assert [p.name for p in discover_inputs(root)] == ["a.txt", "b.txt"]
assert counts.bigram[("人工", "智能")] == 2
assert ("结尾", "下一行") not in counts.bigram
assert spilled == in_memory
```

Include malformed UTF-8, ignored non-`.txt`, no symlink traversal, no cross-line N-grams, and a forced spill threshold of two records.

- [ ] **Step 2: Verify tests fail**

Run: `python -m pytest tools/ngram_builder/tests/test_counter.py -q`
Expected: FAIL because `counter.py` does not exist.

- [ ] **Step 3: Implement streaming two-pass-compatible counting**

```python
@dataclass
class CountSet:
    unigram: Mapping[str, int]
    bigram: Mapping[tuple[str, str], int]
    trigram: Mapping[tuple[str, str, str], int]
    sentence_count: int
    token_count: int
```

Implement an in-memory accumulator and deterministic sorted chunk runs merged with `heapq.merge`. An excluded token resets the current N-gram window so pruning never bridges OOV tokens. Temporary runs live under `--work-dir` and are removed only after successful merge.

- [ ] **Step 4: Run focused tests**

Run: `python -m pytest tools/ngram_builder/tests/test_counter.py -q`
Expected: PASS, including byte-equivalent count serialization across spill limits.

- [ ] **Step 5: Commit**

```powershell
git add tools/ngram_builder/counter.py tools/ngram_builder/tests
git commit -m "feat: add deterministic ngram counting"
```

### Task 3: Vocabulary pruning and sparse MLE probabilities

**Files:**
- Create: `tools/ngram_builder/probability.py`
- Create: `tools/ngram_builder/tests/test_probability.py`

**Interfaces:**
- Consumes: raw and vocabulary-filtered `CountSet` values.
- Produces: `select_vocabulary(unigram, min_count, max_vocabulary) -> tuple[str, ...]`, `ProbabilityTables(unigram, bigram, trigram)`, `calculate_probabilities(counts, order, thresholds) -> ProbabilityTables`.

- [ ] **Step 1: Add failing selection/probability tests**

```python
assert select_vocabulary({"乙": 2, "甲": 2, "丙": 1}, 2, 1) == ("乙",)
assert tables.unigram["人工"] == pytest.approx(math.log(2 / 3))
assert tables.bigram[("人工", "智能")] == pytest.approx(math.log(2 / 2))
assert all(math.isfinite(v) and v <= 0.0 for v in tables.all_values())
```

The tie test must derive expected order from `word.encode("utf-8")`, not Python locale order. Add min-count and no-renormalization assertions.

- [ ] **Step 2: Verify tests fail**

Run: `python -m pytest tools/ngram_builder/tests/test_probability.py -q`
Expected: FAIL because `probability.py` does not exist.

- [ ] **Step 3: Implement deterministic selection and float32-ready logs**

```python
def utf8_key(word: str) -> bytes:
    return word.encode("utf-8")

def select_vocabulary(counts, min_count, max_vocabulary):
    eligible = [item for item in counts.items() if item[1] >= min_count]
    eligible.sort(key=lambda item: (-item[1], utf8_key(item[0])))
    selected = eligible if max_vocabulary == 0 else eligible[:max_vocabulary]
    return tuple(sorted((word for word, _ in selected), key=utf8_key))
```

Use retained unigram counts for bigram denominators and unthresholded retained bigram counts for trigram denominators. Reject zero denominators, positive logs, infinities, and NaNs.

- [ ] **Step 4: Run focused tests**

Run: `python -m pytest tools/ngram_builder/tests/test_probability.py -q`
Expected: PASS.

- [ ] **Step 5: Commit**

```powershell
git add tools/ngram_builder/probability.py tools/ngram_builder/tests/test_probability.py
git commit -m "feat: add ngram pruning and probabilities"
```

### Task 4: Single-source `.ngram v1` compiler and validator

**Files:**
- Create: `tools/ngram_builder/ngram_format.py`
- Create: `tools/ngram_builder/tests/test_ngram_format.py`
- Modify: `tools/ngram_builder/ngram_builder.py`

**Interfaces:**
- Consumes: selected vocabulary plus `ProbabilityTables`.
- Produces: `compile_ngram(vocabulary, tables, order) -> bytes`, `validate_ngram(data: bytes) -> NgramMetadata`, `write_ngram(path: Path, data: bytes) -> None`.

- [ ] **Step 1: Add failing binary-layout tests**

```python
assert HEADER_STRUCT.size == 112
assert VOCABULARY_STRUCT.size == 16
assert metadata.magic == b"NIANGRM\0"
assert metadata.vocabulary_count == metadata.unigram_count
assert zlib.crc32(data[112:]) & 0xFFFFFFFF == metadata.content_crc32
```

Cover order 1/2/3 section counts, UTF-8 vocabulary ordering, contiguous IDs, tuple ordering, alignment, and corrupt version/CRC/offset/ID/probability rejection.

- [ ] **Step 2: Verify tests fail**

Run: `python -m pytest tools/ngram_builder/tests/test_ngram_format.py -q`
Expected: FAIL because `ngram_format.py` does not exist.

- [ ] **Step 3: Move all packing logic into `ngram_format.py`**

```python
MAGIC = b"NIANGRM\0"
VERSION = 1
BYTE_ORDER = 0x01020304
HEADER_STRUCT = struct.Struct("<8sIIIIQQQQQQQQQQII")
VOCABULARY_STRUCT = struct.Struct("<QII")
UNIGRAM_STRUCT = struct.Struct("<If")
BIGRAM_STRUCT = struct.Struct("<IIf")
TRIGRAM_STRUCT = struct.Struct("<IIIf")
```

Validate the complete file before writing. `ngram_builder.py` becomes a thin compatibility CLI importing the shared compiler; it keeps `input output --order` and defaults to thresholds 1/unlimited.

- [ ] **Step 4: Run focused and legacy smoke tests**

Run: `python -m pytest tools/ngram_builder/tests/test_ngram_format.py -q`
Expected: PASS.

Run: `python tools/ngram_builder/ngram_builder.py tools/ngram_builder/tests/fixtures/small_corpus.txt build/small.ngram --order 3`
Expected: exit 0 and a validated output file.

- [ ] **Step 5: Commit**

```powershell
git add tools/ngram_builder/ngram_format.py tools/ngram_builder/ngram_builder.py tools/ngram_builder/tests
git commit -m "feat: compile validated ngram v1 models"
```

### Task 5: Pipeline CLI, atomic output, reports, and documentation

**Files:**
- Create: `tools/ngram_builder/build_ngram.py`
- Create: `tools/ngram_builder/report.py`
- Create: `tools/ngram_builder/README.md`
- Create: `tools/ngram_builder/.gitignore`
- Create: `tools/ngram_builder/corpus/README.md`
- Create: `tools/ngram_builder/corpus/source_manifest.md`
- Create: `tools/ngram_builder/tests/test_build_ngram.py`
- Create: `data/language/README.md`
- Create: `data/language/.gitignore`
- Modify: `data/README.md`

**Interfaces:**
- Consumes: all Task 1-4 functions.
- Produces: `BuildConfig`, `build_model(config: BuildConfig) -> BuildResult`, deterministic report dictionaries, `<output>.report.json`.

- [ ] **Step 1: Add failing pipeline/report tests**

```python
result = build_model(BuildConfig(input_path=corpus, output_path=model, order=3))
assert validate_ngram(model.read_bytes()).order == 3
assert json.loads(report.read_text(encoding="utf-8"))["whole_file_sha256"] == sha256(model)
assert not target.exists()  # when build_model raises before atomic replace
```

Use two different input directory creation orders and two builds to assert identical `.ngram` bytes. Assert the stable report subset is identical and source paths are relative, sorted, and hashed.

- [ ] **Step 2: Verify tests fail**

Run: `python -m pytest tools/ngram_builder/tests/test_build_ngram.py -q`
Expected: FAIL because the pipeline entry point does not exist.

- [ ] **Step 3: Implement `BuildConfig` and orchestration**

```python
@dataclass(frozen=True)
class BuildConfig:
    input_path: Path
    output_path: Path
    order: int = 3
    min_unigram_count: int = 1
    min_bigram_count: int = 1
    min_trigram_count: int = 1
    max_vocabulary: int = 0
    max_count_entries: int = 1_000_000
    work_dir: Path | None = None
    tokenizer_name: str = "pretokenized"
```

Perform raw-unigram pass, deterministic vocabulary selection, retained-count pass, probability computation, compilation, validation, temporary-file write, `os.replace`, and JSON report emission. Use `argparse` options exactly as specified in the design. Expose `--tokenizer {pretokenized,simple}` with `pretokenized` as the default. Document `simple` as test/experimental-only and never use it in the formal `core.ngram` build command.

- [ ] **Step 4: Write corpus and release documentation**

Document strict UTF-8 input, one sentence per line, pre-tokenized Chinese requirement, NFKC/punctuation policy, options, source manifest fields, licenses, formal-artifact release policy, and examples for both the new and legacy command.

- [ ] **Step 5: Run focused tests**

Run: `python -m pytest tools/ngram_builder/tests/test_build_ngram.py -q`
Expected: PASS.

- [ ] **Step 6: Commit**

```powershell
git add -f tools/ngram_builder data/language data/README.md
git commit -m "feat: add reproducible ngram build pipeline"
```

### Task 6: CMake-generated cross-language compatibility fixture

**Files:**
- Modify: `tests/CMakeLists.txt`
- Modify: `tests/unit/test_ngram.cpp`
- Modify: `tests/unit/test_main.cpp`
- Create: `tests/unit/data/ngram_builder_corpus.txt`

**Interfaces:**
- Consumes: `build_ngram.py`, corpus fixture, current `NgramLoader`/`NgramModel`.
- Produces: CMake build target output `${CMAKE_CURRENT_BINARY_DIR}/tmp/ngram_builder_fixture.ngram` and C++ test `test_ngram_builder_compatibility()`.

- [ ] **Step 1: Add the C++ test declaration/registration before implementation**

```cpp
void test_ngram_builder_compatibility();
register_test(test_ngram_builder_compatibility, "ngram_builder_compatibility");
```

Add a test body that opens `NIAN_TEST_NGRAM_BUILDER_MODEL`, asserts `NgramLoader::Load`, `NgramModel::Load`, expected trigram preference, and finite fallback score.

- [ ] **Step 2: Configure and run to verify failure**

Run: `cmake -S . -B build -DNIAN_BUILD_TESTS=ON`
Expected: configuration/build fails until the fixture generation dependency and test-data macro exist.

- [ ] **Step 3: Add a Python custom command and dependency**

```cmake
find_package(Python3 REQUIRED COMPONENTS Interpreter)
set(NIAN_NGRAM_BUILDER_MODEL "${CMAKE_CURRENT_BINARY_DIR}/tmp/ngram_builder_fixture.ngram")
add_custom_command(
    OUTPUT "${NIAN_NGRAM_BUILDER_MODEL}"
    COMMAND "${Python3_EXECUTABLE}" "${PROJECT_SOURCE_DIR}/tools/ngram_builder/build_ngram.py"
            --input "${CMAKE_CURRENT_SOURCE_DIR}/unit/data/ngram_builder_corpus.txt"
            --output "${NIAN_NGRAM_BUILDER_MODEL}" --order 3
    DEPENDS "${PROJECT_SOURCE_DIR}/tools/ngram_builder/build_ngram.py"
            "${CMAKE_CURRENT_SOURCE_DIR}/unit/data/ngram_builder_corpus.txt"
    VERBATIM)
add_custom_target(nian_ngram_builder_fixture DEPENDS "${NIAN_NGRAM_BUILDER_MODEL}")
add_dependencies(nian_tests nian_ngram_builder_fixture)
```

Pass the output path through `target_compile_definitions(nian_tests PRIVATE NIAN_TEST_NGRAM_BUILDER_MODEL="...")`. Add all imported Python modules as custom-command dependencies.

- [ ] **Step 4: Build and run the compatibility test**

Run: `cmake --build build --config Debug --target nian_tests`
Expected: fixture builds before `nian_tests` links.

Run: `ctest --test-dir build -C Debug --output-on-failure`
Expected: `nian_unit_tests` PASS, including the new builder artifact test.

- [ ] **Step 5: Commit**

```powershell
git add tests/CMakeLists.txt tests/unit/test_main.cpp tests/unit/test_ngram.cpp tests/unit/data/ngram_builder_corpus.txt
git commit -m "test: load ngram builder output in runtime"
```

### Task 7: Final fixtures, test matrix, and documentation reconciliation

**Files:**
- Create: `tools/ngram_builder/tests/fixtures/golden.ngram`
- Create: `tools/ngram_builder/tests/fixtures/golden.report.json`
- Modify: `docs/language-intelligence.md`
- Modify: `README.md`

**Interfaces:**
- Consumes: stable builder pipeline and complete test suite.
- Produces: a documented, tiny golden model and accurate project-facing build instructions.

- [ ] **Step 1: Add failing golden/regression assertions**

```python
assert build_bytes == (fixtures / "golden.ngram").read_bytes()
assert stable_report(result.report) == json.loads(golden_report.read_text())
```

Generate the fixture only from `small_corpus.txt`; do not include external or large data.

- [ ] **Step 2: Generate and inspect the fixture**

Run: `python tools/ngram_builder/build_ngram.py --input tools/ngram_builder/tests/fixtures/small_corpus.txt --output tools/ngram_builder/tests/fixtures/golden.ngram --order 3`
Expected: a small validated model and report; inspect reported vocabulary/record counts and checksum before accepting it.

- [ ] **Step 3: Update public-facing docs**

State that v0.3 Runtime exists, this pipeline emits compatible v1 resources, formal corpus must be pre-tokenized and licensed, and no production `core.ngram` is committed yet. Link `docs/language-intelligence.md` and the builder README.

- [ ] **Step 4: Run all Python builder tests**

Run: `python -m pytest tools/ngram_builder/tests -q`
Expected: PASS with no skipped correctness tests.

- [ ] **Step 5: Commit**

```powershell
git add -f tools/ngram_builder/tests/fixtures docs/language-intelligence.md README.md
git commit -m "docs: document ngram resource build workflow"
```

### Task 8: Full verification, review, and integration

**Files:**
- Review: all changed files only.

**Interfaces:**
- Consumes: implementation from Tasks 1-7.
- Produces: verified feature branch ready to merge into `main`.

- [ ] **Step 1: Run static Python compilation**

Run: `python -m py_compile tools/ngram_builder/*.py`
Expected: exit 0.

- [ ] **Step 2: Run full Python suite**

Run: `python -m pytest tools/ngram_builder/tests -q`
Expected: all tests PASS.

- [ ] **Step 3: Configure, build, and run C++ tests from scratch**

Run: `cmake -S . -B build -DNIAN_BUILD_TESTS=ON`
Expected: CMake finds Python3 and configures successfully.

Run: `cmake --build build --config Debug --target nian_tests`
Expected: `nian_core`, generated builder fixture, and `nian_tests` build successfully.

Run: `ctest --test-dir build -C Debug --output-on-failure`
Expected: `1/1` test PASS.

- [ ] **Step 4: Review scope and repository state**

Run: `git diff main...HEAD --stat` and `git status --short`
Expected: only builder, builder tests/fixtures/docs/data-language metadata, and test integration changes; no `build/`, `__pycache__/`, corpus source, or generated production `core.ngram` tracked.

- [ ] **Step 5: Commit any verification-only documentation adjustment and merge**

If verification reveals a real documentation correction, stage and commit that exact file in the feature worktree. Do not create an empty verification commit. After all feature-branch commits and verification are complete, merge from the primary worktree:

```powershell
git -C "E:/Development projects/Nian/nian-ime" merge --no-ff feat/v0.3-ngram-resource-pipeline -m "merge: add reproducible ngram resource pipeline"
```
