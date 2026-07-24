# NianAnalyzer v1 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add the Phase 1 NianAnalyzer input-understanding framework with weighted-lattice output while preserving every existing splitter, lexicon, decoder, DAG, Viterbi, ranker, and user-dictionary API.

**Architecture:** NianAnalyzer is an orchestration layer over immutable syllable resources, normalization, bounded lattice segmentation, and fuzzy edge decoration. Existing `nian_split` remains unchanged and is consumed through a legacy adapter; Decoder integration is explicitly deferred to Phase 2.

**Tech Stack:** C++17, STL contiguous containers, existing CMake build, custom C++ unit runner, CTest


## Implementation Checkpoint — 2026-07-23

> Date note: this plan file was previously created with `2026-07-24` in its
> filename. The current session system date is `2026-07-23`; the filename is
> retained to avoid breaking existing references.

### Staged implementation status

- **Staged Task 1 — complete:** analyzer contracts/config, immutable resources,
  syllable inventory, and read-only legacy split adapter.
- **Staged Task 2 — complete:** normalization layer with owning output,
  bidirectional raw/normalized UTF-8 byte-boundary maps, hard apostrophe
  boundaries, Unicode whitespace handling, invalid-input diagnostics, and
  malformed UTF-8 safety.
- **Next staged task:** exact weighted segmentation lattice only. Do not begin
  fuzzy expansion, analyzer orchestration, Decoder integration, or Session
  integration in the same change.

### Implemented normalization contract

The staged implementation intentionally refines the early sketch in Task 3:

```cpp
struct NormalizedInput {
    std::string normalized_input;
    std::vector<size_t> normalized_to_raw;
    std::vector<size_t> raw_to_normalized;
    std::vector<size_t> hard_boundaries;
    uint32_t invalid_character_count = 0;
};

NormalizedInput NormalizeInput(const InputSnapshot& input);
```

Offsets are UTF-8 byte boundaries. Native `size_t` offsets avoid a silent
contract failure for input larger than `UINT32_MAX`. Session-local prefix cache
reuse remains deferred until `AnalyzerState` and orchestration are introduced;
Task 2 performs deterministic full normalization and has no Decoder, dictionary,
or Session dependency.

### Checkpoint commits

```text
ff13842 feat: add analyzer core resources and legacy adapter
b1bb250 fix: reject empty analyzer syllable prefixes
88f160c feat: add analyzer normalization metadata
608f120 fix: harden analyzer input normalization
```

### Verification at checkpoint

- Debug clean build: passed.
- Release clean build: passed.
- Debug CTest: passed.
- Release CTest: passed.
- Custom unit runner: 107 registered tests, 0 failures.
- Existing unrelated `splitter_apostrophe` test remains `SKIP (TODO)`.
- No changes to Decoder, DAG, Viterbi, Lexicon, CandidateRanker,
  UserDictionary, `nian_split`, or the legacy pinyin splitter.

---

## Global Constraints

- Do not delete or rename `src/engine/nian_split.*`.
- Do not delete or rename `src/input/pinyin/splitter/*`.
- Do not change Decoder, DAG, Viterbi, CandidateRanker, Lexicon, or UserDictionary algorithms in Phase 1.
- Do not change public behavior of existing APIs.
- Do not query a Chinese lexicon from NianAnalyzer.
- Do not eagerly enumerate all segmentation/fuzzy combinations.
- Use a weighted lattice as the primary output.
- Keep shared resources immutable; keep mutable cache state per Session.
- Add no external runtime dependency.
- Keep all existing C++ and Python tests passing.

---

## 1. Locked File Structure

### New production files

```text
src/input/analyzer/
|-- analyzer.h                    Public NianAnalyzer and AnalyzerState API
|-- analyzer.cpp                  Pipeline orchestration and budget enforcement
|-- types.h                       Stable input, lattice, path, result, and diagnostic types
|-- config.h                      Analyzer feature flags and bounded resource budgets
|-- resources.h                   Immutable shared AnalyzerResources interface
|-- resources.cpp                 Default resource construction
|-- normalization/
|   |-- normalizer.h              NormalizationResult and normalizer interface
|   `-- normalizer.cpp            Existing-normalizer adapter plus offset/boundary mapping
|-- syllable/
|   |-- inventory.h               SyllableId and immutable inventory lookup API
|   `-- inventory.cpp             Inventory built from existing nian_split data
|-- segmentation/
|   |-- segmenter.h               Weighted base-lattice builder and bounded path materializer
|   `-- segmenter.cpp             Exact/incomplete segmentation implementation
|-- fuzzy/
|   |-- fuzzy_expander.h          Fuzzy edge decoration API
|   `-- fuzzy_expander.cpp        Existing fuzzy-rule adapter with validation and penalties
`-- adapters/
    |-- legacy_split_adapter.h    Read-only adapter over nian_split APIs
    `-- legacy_split_adapter.cpp  Calls existing functions without copying their implementation
```

### New test file

```text
tests/unit/test_analyzer.cpp
```

### Existing files modified only for build/test registration

```text
CMakeLists.txt
tests/CMakeLists.txt
tests/unit/test_main.cpp
```

No existing production implementation file is modified in Phase 1.

---

## 2. Core Contracts

All public types live in `nian::input::analyzer`.

### 2.1 Primitive identifiers

```cpp
using NodeId = uint32_t;
using EdgeId = uint32_t;
using SyllableId = uint16_t;

inline constexpr SyllableId kInvalidSyllableId =
    std::numeric_limits<SyllableId>::max();
```

The 417-syllable inventory fits in `uint16_t`; node and edge IDs remain
`uint32_t` for future long-input and mixed-input support.

### 2.2 InputSnapshot

```cpp
enum class InputMode : uint8_t {
    Pinyin,
    Mixed,
};

struct InputSnapshot {
    std::string_view raw_input;
    size_t cursor_position = 0;
    InputMode mode = InputMode::Pinyin;
    uint64_t revision = 0;
};
```

`raw_input` is borrowed only during `Analyze()`. No result or cache stores the
view after the call returns.

### 2.3 Spans and analysis classification

```cpp
struct InputSpan {
    uint32_t raw_begin = 0;
    uint32_t raw_end = 0;
    uint32_t normalized_begin = 0;
    uint32_t normalized_end = 0;
};

enum class AnalysisKind : uint8_t {
    FullPinyin,
    IncompletePinyin,
    Jianpin,
    Literal,
    Number,
    Separator,
    Unknown,
};

enum AnalysisFlag : uint16_t {
    kAnalysisNone = 0,
    kAnalysisExact = 1u << 0,
    kAnalysisFuzzy = 1u << 1,
    kAnalysisTypoCorrected = 1u << 2,
    kAnalysisExplicitBoundary = 1u << 3,
    kAnalysisGenerated = 1u << 4,
};
```

### 2.4 CSR-style weighted lattice

```cpp
struct AnalysisNode {
    uint32_t first_edge = 0;
    uint16_t edge_count = 0;
    uint16_t flags = 0;
};

struct AnalysisEdge {
    NodeId to = 0;
    InputSpan span;
    SyllableId syllable = kInvalidSyllableId;
    AnalysisKind kind = AnalysisKind::Unknown;
    uint16_t flags = kAnalysisNone;
    float cost = 0.0f;
};

struct AnalysisLattice {
    std::vector<AnalysisNode> nodes;
    std::vector<AnalysisEdge> edges;
};
```

The source node is implicit from `AnalysisNode::first_edge/edge_count`. Edges
are contiguous, making downstream traversal cache-friendly and avoiding one
`vector` allocation per node.

### 2.5 Optional materialized path

```cpp
struct AnalysisPath {
    std::vector<EdgeId> edges;
    float total_cost = 0.0f;
};
```

Paths are compatibility/diagnostic views. The lattice remains the primary
contract and path materialization is capped by configuration.

### 2.6 Diagnostics and result ownership

```cpp
struct AnalysisDiagnostics {
    uint32_t exact_edge_count = 0;
    uint32_t fuzzy_edge_count = 0;
    uint32_t pruned_edge_count = 0;
    uint32_t invalid_character_count = 0;
    bool cache_prefix_reused = false;
};

struct AnalysisResult {
    std::shared_ptr<const AnalyzerResources> resources;
    std::string normalized_input;
    std::vector<uint32_t> normalized_to_raw;
    std::vector<uint32_t> hard_boundaries;
    AnalysisLattice lattice;
    std::vector<AnalysisPath> top_paths;
    AnalysisDiagnostics diagnostics;
    bool fully_recognized = false;
    bool has_incomplete_tail = false;
};
```

`types.h` forward-declares `AnalyzerResources`; `resources.h` provides the
complete definition. This prevents the core lattice types from including
normalization, segmentation, fuzzy, or legacy headers.

The result owns all per-request buffers and retains immutable resources so a
`SyllableId` remains resolvable even if the result outlives the Analyzer
instance.

### 2.7 AnalyzerConfig

```cpp
struct AnalyzerConfig {
    size_t max_materialized_paths = 16;
    size_t segmentation_beam_width = 32;
    size_t max_edges_per_position = 16;
    size_t max_fuzzy_edges_per_exact_edge = 2;
    float max_analysis_cost = 8.0f;
    float incomplete_tail_cost = 0.5f;
    float fuzzy_base_cost = 0.75f;
    bool enable_fuzzy = true;
    bool enable_jianpin = false;
    bool enable_typo = false;
    bool enable_mixed_input = false;
};
```

Phase 1 reserves jianpin, typo, and mixed-input switches but does not add full
models for them. Disabled features must not generate edges.

---

## 3. NianAnalyzer API, Lifecycle, and Thread Safety

### Public API

```cpp
class AnalyzerState {
public:
    void Reset();

private:
    friend class NianAnalyzer;
    uint64_t previous_revision_ = 0;
    std::string previous_raw_input_;
    std::string previous_normalized_input_;
    std::vector<uint32_t> previous_normalized_to_raw_;
    std::vector<uint32_t> previous_hard_boundaries_;
};

class NianAnalyzer {
public:
    explicit NianAnalyzer(
        std::shared_ptr<const AnalyzerResources> resources);

    AnalysisResult Analyze(
        const InputSnapshot& input,
        const AnalyzerConfig& config = {}) const;

    AnalysisResult Analyze(
        const InputSnapshot& input,
        AnalyzerState& state,
        const AnalyzerConfig& config = {}) const;

    const AnalyzerResources& resources() const;

private:
    std::shared_ptr<const AnalyzerResources> resources_;
};
```

The immutable resource surface is intentionally narrow:

```cpp
class AnalyzerResources {
public:
    const SyllableInventory& syllables() const;
    const LegacySplitAdapter& legacy_split() const;
};
```

### Lifecycle

- Engine constructs one immutable `AnalyzerResources` instance.
- Engine or Pipeline may construct one reusable `NianAnalyzer` per Engine.
- Each Session owns one `AnalyzerState`.
- Each Analyze call returns an owning `AnalysisResult`.

### Thread safety

- `AnalyzerResources` is immutable after construction.
- `NianAnalyzer::Analyze(input, config)` is safe for concurrent calls.
- Different Sessions may concurrently call the stateful overload with
  different `AnalyzerState` objects.
- Concurrent use of the same `AnalyzerState` is unsupported and documented.
- No mutable global singleton cache is added.

---

## 4. Legacy Adapter Design

Phase 1 uses the old implementation as a compatibility source without making
old code depend on NianAnalyzer.

### Adapter interface

```cpp
class LegacySplitAdapter {
public:
    const std::vector<std::string>& syllables() const;
    bool is_complete(std::string_view value) const;
    bool is_prefix(std::string_view value) const;
    std::vector<std::string> best_path(std::string_view value) const;
    std::vector<std::vector<std::string>> explicit_segments(
        std::string_view value) const;
};
```

### Delegation rules

- `syllables()` returns `engine::intact_pinyin_list()`.
- `is_complete()` reads `engine::intact_pinyin_set()`.
- `is_prefix()` reads `engine::prefix_pinyin_set()`.
- `best_path()` calls `engine::cut_min_segments()`.
- `explicit_segments()` calls `engine::segment()`.
- No syllable table, DP body, or apostrophe logic is copied into the adapter.
- Phase 1 does not modify `nian_split.h/cpp`.

`SyllableInventory` creates stable IDs from the adapter's syllable view once
during immutable resource construction. The new segmenter uses the inventory,
while the legacy best-path functions remain available for parity tests.

The existing `IPinyinSplitter` remains untouched in Phase 1. A reverse adapter
from `IPinyinSplitter` to NianAnalyzer is deferred until Decoder integration
has proven the new lattice contract.

---

## 5. Implementation Tasks

### Task 1: Add Core Types, Config, and Build Registration

**Files:**
- Create: `src/input/analyzer/types.h`
- Create: `src/input/analyzer/config.h`
- Create: `tests/unit/test_analyzer.cpp`
- Modify: `CMakeLists.txt`
- Modify: `tests/CMakeLists.txt`
- Modify: `tests/unit/test_main.cpp`

**Produces:** The exact contracts in Sections 2.1-2.7 and registered analyzer
test functions.

- [ ] Add failing compile/runtime tests for default config values, compact node
  layout expectations, empty lattice construction, and `InputSnapshot` defaults.
- [ ] Register `test_analyzer_types_and_defaults` in the custom test runner.
- [ ] Add the future analyzer sources to `nian_core` only as each task creates
  them; do not add empty `.cpp` files that contain no behavior.
- [ ] Build Debug and confirm failure occurs because the analyzer headers do
  not yet exist.
- [ ] Add the minimal type/config declarations and rebuild until the new test
  passes.
- [ ] Run full Debug CTest.
- [ ] Commit: `feat: add NianAnalyzer core contracts`

### Task 2: Add Immutable Resources and Legacy Split Adapter

**Files:**
- Create: `src/input/analyzer/resources.h`
- Create: `src/input/analyzer/resources.cpp`
- Create: `src/input/analyzer/syllable/inventory.h`
- Create: `src/input/analyzer/syllable/inventory.cpp`
- Create: `src/input/analyzer/adapters/legacy_split_adapter.h`
- Create: `src/input/analyzer/adapters/legacy_split_adapter.cpp`
- Modify: `tests/unit/test_analyzer.cpp`
- Modify: `CMakeLists.txt`

**Consumes:** `SyllableId`, `kInvalidSyllableId`.

**Produces:**

```cpp
class SyllableInventory {
public:
    std::optional<SyllableId> Find(std::string_view text) const;
    std::string_view Resolve(SyllableId id) const;
    bool IsPrefix(std::string_view text) const;
    size_t size() const;
};

std::shared_ptr<const AnalyzerResources> CreateDefaultAnalyzerResources();
```

- [ ] Add tests asserting exactly 417 stable syllable IDs, successful `ni`,
  `hao`, and `zhong` lookup, invalid `xyz`, and round-trip ID resolution.
- [ ] Add parity tests comparing adapter complete/prefix/best-path behavior with
  the existing public `nian_split` functions.
- [ ] Run the tests and confirm they fail before implementation.
- [ ] Implement the adapter only by calling existing APIs.
- [ ] Build immutable inventory lookup maps once in resource construction.
- [ ] Run full Debug CTest.
- [ ] Commit: `feat: add analyzer syllable resources and legacy adapter`

### Task 3: Add Normalization With Offset and Boundary Mapping

**Files:**
- Create: `src/input/analyzer/normalization/normalizer.h`
- Create: `src/input/analyzer/normalization/normalizer.cpp`
- Modify: `tests/unit/test_analyzer.cpp`
- Modify: `CMakeLists.txt`

**Produces:**

```cpp
struct NormalizationResult {
    std::string normalized_input;
    std::vector<uint32_t> normalized_to_raw;
    std::vector<uint32_t> hard_boundaries;
    uint32_t invalid_character_count = 0;
};

NormalizationResult NormalizeInput(
    const InputSnapshot& input,
    AnalyzerState* state = nullptr);
```

- [ ] Add tests for `NI Hao -> nihao`, uppercase mapping, apostrophe boundary
  position, empty input, and `ni@hao` invalid-character diagnostics.
- [ ] Verify no output contains a borrowed view into the input buffer.
- [ ] Run tests and confirm failure before implementation.
- [ ] Delegate normalized-string behavior to the existing pinyin normalizer and
  build offset/boundary metadata without changing its public API.
- [ ] Implement safe prefix reuse only for a strict append with consecutive
  revision; all other edits fall back to full normalization.
- [ ] Run full Debug CTest.
- [ ] Commit: `feat: add analyzer normalization metadata`

### Task 4: Build the Exact Weighted Segmentation Lattice

**Files:**
- Create: `src/input/analyzer/segmentation/segmenter.h`
- Create: `src/input/analyzer/segmentation/segmenter.cpp`
- Modify: `tests/unit/test_analyzer.cpp`
- Modify: `CMakeLists.txt`

**Produces:**

```cpp
AnalysisLattice BuildExactLattice(
    const NormalizationResult& input,
    const SyllableInventory& inventory,
    const AnalyzerConfig& config,
    AnalysisDiagnostics& diagnostics);

std::vector<AnalysisPath> MaterializeTopPaths(
    const AnalysisLattice& lattice,
    size_t max_paths,
    size_t beam_width,
    float max_cost,
    AnalysisDiagnostics& diagnostics);
```

- [ ] Add a syllable-recognition test for the exact `ni` edge.
- [ ] Add a multi-path test proving the `xian` lattice contains both `xian`
  and the connected `xi -> an` route.
- [ ] Add an apostrophe test proving `xi'an` has a hard boundary and no edge
  crosses it.
- [ ] Add a path-budget test asserting materialized paths never exceed config.
- [ ] Add an incomplete-tail test for a valid syllable prefix at input end.
- [ ] Run tests and confirm failure before implementation.
- [ ] Build temporary `(from, edge)` records, apply per-position limits, then
  flatten once into CSR node/edge vectors.
- [ ] Match no more than the inventory maximum syllable length from each
  position and avoid substring allocation in the hot loop.
- [ ] Materialize paths with bounded cost-ordered DP/backpointers; never create
  all complete paths before applying `max_paths` and beam width.
- [ ] Run full Debug CTest.
- [ ] Commit: `feat: add weighted analyzer segmentation lattice`

### Task 5: Add Bounded Fuzzy Edge Decoration

**Files:**
- Create: `src/input/analyzer/fuzzy/fuzzy_expander.h`
- Create: `src/input/analyzer/fuzzy/fuzzy_expander.cpp`
- Modify: `tests/unit/test_analyzer.cpp`
- Modify: `CMakeLists.txt`

**Produces:**

```cpp
AnalysisLattice AddFuzzyEdges(
    const AnalysisLattice& exact_lattice,
    const SyllableInventory& inventory,
    const AnalyzerConfig& config,
    AnalysisDiagnostics& diagnostics);
```

- [ ] Add a test proving `si` retains its exact edge and gains a weighted `shi`
  edge when fuzzy mode is enabled.
- [ ] Assert the fuzzy edge has the same input span, a different syllable ID,
  `kAnalysisFuzzy`, and positive cost.
- [ ] Add tests proving fuzzy disabled adds no edge and per-exact-edge limits
  are enforced.
- [ ] Run tests and confirm failure before implementation.
- [ ] Call the existing fuzzy-variant function; do not copy fuzzy rule tables.
- [ ] Discard variants absent from the syllable inventory and deduplicate IDs.
- [ ] Merge fuzzy edges into temporary adjacency lists and flatten once, rather
  than repeatedly inserting into CSR vectors.
- [ ] Run full Debug CTest.
- [ ] Commit: `feat: add bounded fuzzy analyzer edges`

### Task 6: Add NianAnalyzer Orchestration and Session State

**Files:**
- Create: `src/input/analyzer/analyzer.h`
- Create: `src/input/analyzer/analyzer.cpp`
- Modify: `tests/unit/test_analyzer.cpp`
- Modify: `CMakeLists.txt`

**Consumes:** Normalization, immutable resources, exact lattice builder, fuzzy
decorator, bounded path materializer.

**Produces:** The NianAnalyzer API in Section 3.

- [ ] Add an end-to-end Analyzer test for `nihao` that checks normalized input,
  connected exact edges, at least one bounded path, and full recognition.
- [ ] Add empty and invalid-input tests asserting no crash, bounded diagnostics,
  and structurally valid empty/unrecognized results.
- [ ] Add two-state isolation tests proving separate Session states do not share
  revisions or cached prefixes.
- [ ] Add stateless concurrent-read coverage using one immutable Analyzer and
  independent inputs/states without timing assertions.
- [ ] Run tests and confirm failure before implementation.
- [ ] Implement orchestration order: normalize, exact lattice, optional fuzzy,
  prune/finalize, optional Top-N materialization, update state.
- [ ] Reject null resources at construction through the project's established
  error strategy; do not introduce exceptions into unrelated modules.
- [ ] Run full Debug CTest.
- [ ] Commit: `feat: add NianAnalyzer v1 orchestration`

### Task 7: Final Regression and Performance-Safety Verification

**Files:**
- Modify only if needed: `tests/unit/test_analyzer.cpp`
- Do not modify existing production modules to make unrelated tests pass.

- [ ] Run Debug build for all targets.
- [ ] Run Debug CTest and require all existing 92+ registrations plus analyzer
  tests to complete with no failure; the existing skipped apostrophe case may
  remain only in the legacy splitter test, while Analyzer apostrophe tests
  must pass.
- [ ] Run Release build and Release CTest to verify assertions remain active.
- [ ] Run all Python dictionary-builder tests.
- [ ] Add a deterministic stress test using a 30-character valid input and
  assert configured edge/path caps, not wall-clock timing.
- [ ] Record diagnostics for exact edges, fuzzy edges, pruned edges, and cache
  reuse in test output to prepare later benchmarks.
- [ ] Confirm `git diff` contains no modifications to Decoder, DAG, Viterbi,
  Lexicon, Ranker, UserDictionary, `nian_split`, or old pinyin splitter files.
- [ ] Commit: `test: verify NianAnalyzer v1 compatibility and bounds`

---

## 6. Required Test Coverage

`tests/unit/test_analyzer.cpp` must register at least:

```text
analyzer_types_and_defaults
analyzer_syllable_inventory
analyzer_legacy_split_parity
analyzer_normalization_offsets
analyzer_exact_syllable
analyzer_multi_path_xian
analyzer_fuzzy_edge
analyzer_apostrophe_boundary
analyzer_invalid_input
analyzer_incomplete_tail
analyzer_path_pruning
analyzer_session_state_isolation
analyzer_end_to_end_nihao
```

The new tests validate Analyzer behavior directly. They do not replace or
disable existing splitter, Decoder, ranker, or persistence tests.

---

## 7. Performance Design Decisions

### Immutable shared resources

- Build syllable IDs and lookup structures once.
- Share through `shared_ptr<const AnalyzerResources>`.
- Do not place request caches inside shared resources.

### Session-local cache

- Phase 1 reuses normalization prefixes for strict append operations.
- Backspace, replacement, cursor edits, revision gaps, or mode changes trigger
  a safe full analysis.
- Full incremental lattice reuse is deferred to Phase 4 after profiling.

### Contiguous memory

- Public lattice uses CSR-style node ranges and one edge vector.
- Temporary adjacency exists only during construction and is flattened once.
- Edges use IDs and spans instead of owning syllable strings.

### Lazy path materialization

- Analyzer always builds the lattice.
- Analyzer builds `top_paths` only when `max_materialized_paths > 0`.
- Candidate Generator integration should consume the lattice directly in
  Phase 2.

### Pruning

- Exact edges receive priority and cannot be removed by fuzzy budget pressure.
- Fuzzy alternatives have a separate per-edge cap.
- Materialized paths use beam width, maximum path count, and maximum cost.
- No wall-clock deadline is enforced in Phase 1; deterministic budgets are
  easier to test. Deadline cancellation may be added after profiling.

---

## 8. Three-Step Execution Summary

### Step 1: Establish contracts and compatibility resources

Implement types/config, immutable syllable inventory, and the read-only legacy
adapter. Existing splitters remain untouched.

### Step 2: Build the bounded analysis pipeline

Implement normalization metadata, exact weighted lattice, lazy Top-N path
materialization, bounded fuzzy edges, and NianAnalyzer orchestration.

### Step 3: Prove compatibility and limits

Register Analyzer tests, run all existing C++/Python suites in Debug and
Release, verify edge/path caps, and confirm no changes to Decoder, dictionary,
ranking, learning, or old splitter algorithms.

---

## 9. Phase 1 Exit Criteria

Phase 1 is complete only when:

1. `NianAnalyzer` returns an owning weighted lattice for raw input.
2. Exact, multi-path, apostrophe, fuzzy, incomplete, and invalid-input tests
   pass.
3. The old `nian_split` and pinyin splitter APIs remain available and unchanged.
4. Decoder, DAG, Viterbi, Lexicon, CandidateRanker, and UserDictionary files are
   untouched.
5. Analyzer resources are immutable and shareable across Sessions.
6. AnalyzerState is isolated per Session.
7. Paths and fuzzy alternatives obey deterministic caps.
8. All existing tests continue to pass.
9. No Decoder integration is attempted before Phase 2.
