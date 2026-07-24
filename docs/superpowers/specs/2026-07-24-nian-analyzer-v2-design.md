# NianAnalyzer v2 Input Analysis Layer Design

**Status:** Draft for review  
**Date:** 2026-07-24  
**Scope:** Input understanding only; no production code changes in this document

## 1. Objective

NianAnalyzer becomes the single input-understanding layer for NianIME v2. It
replaces the architectural role of a simple `PinyinSplitter` and provides a
stable foundation for:

- pinyin normalization;
- multi-path syllable segmentation;
- fuzzy pinyin;
- jianpin;
- typo tolerance;
- mixed literal, number, and pinyin input;
- incremental analysis;
- future context-aware analysis.

NianAnalyzer does not query Chinese lexicons, select words, decode sentences,
rank final candidates, or own user-learning state.

## 2. Position in the Engine

```text
Raw key events
    |
    v
Input Processor
    |
    | InputSnapshot
    v
NianAnalyzer
    |
    | AnalysisResult / AnalysisLattice
    v
Candidate Generator
    |
    | Candidate Lattice
    v
Decoder
    |
    | Top-N hypotheses
    v
Ranker
    |
    v
Final Top-K
    |
    +---- user selection ----> Personalization / UserDictionary
```

### 2.1 Input Processor

Owns composition state, cursor movement, append, backspace, separators, input
mode, and revision tracking. It does not perform syllable segmentation or
dictionary lookup.

### 2.2 NianAnalyzer

Converts an input snapshot into a compact weighted analysis lattice. It owns
normalization, syllable recognition, segmentation alternatives, fuzzy rules,
typo alternatives, jianpin recognition, mixed-input classification, and
analysis pruning.

### 2.3 Candidate Generator

Consumes the analysis lattice and queries static, user, and domain lexicons.
It produces lexical arcs without moving input-understanding logic into the
dictionary layer.

### 2.4 Decoder

Searches the candidate lattice with Viterbi/K-best beam search and optional
context-model state. The Decoder must not create or own NianAnalyzer.

### 2.5 Ranker and Personalization

The Ranker reranks decoder hypotheses. Personalization observes committed
selections and updates user data. Neither is owned by NianAnalyzer.

## 3. Proposed Module Structure

```text
src/input/analyzer/
|-- analyzer.h
|-- analyzer.cpp
|-- types.h
|-- config.h
|-- normalization/
|   |-- normalizer.h
|   `-- normalizer.cpp
|-- syllable/
|   |-- inventory.h
|   |-- inventory.cpp
|   |-- trie.h
|   `-- trie.cpp
|-- segmentation/
|   |-- segmenter.h
|   `-- segmenter.cpp
|-- fuzzy/
|   |-- fuzzy_model.h
|   `-- fuzzy_model.cpp
|-- typo/
|   |-- typo_model.h
|   `-- typo_model.cpp
`-- adapters/
    |-- legacy_split_adapter.h
    `-- legacy_split_adapter.cpp
```

### 3.1 `analyzer.h/.cpp`

Provides the public analyzer entry point and orchestrates the submodules. It
enforces request budgets and builds `AnalysisResult`; individual algorithms
remain in focused components.

### 3.2 `types.h`

Defines the stable boundary types shared with Candidate Generator:

- `InputSnapshot`;
- `InputSpan`;
- `AnalysisEdge`;
- `AnalysisNode`;
- `AnalysisLattice`;
- `AnalysisPath`;
- `AnalysisResult`;
- diagnostics, kinds, and flags.

It must not include Lexicon, Decoder, Ranker, or UserDictionary headers.

### 3.3 `config.h`

Defines analyzer budgets and feature switches, including beam width, maximum
materialized paths, fuzzy/typo limits, cost thresholds, mixed-input mode, and
latency budget.

### 3.4 Normalization

Normalizes letter case, spaces, apostrophes, and accepted pinyin spellings
while preserving raw-to-normalized offsets. Unknown characters become typed
literal/unknown spans instead of being silently discarded when mixed input is
enabled.

### 3.5 Syllable Inventory

Owns the canonical syllable table and maps syllables to stable numeric
`SyllableId` values. Trie details remain private. The 417-syllable data now in
`nian_split` migrates here without changing behavior during the first phase.

### 3.6 Segmentation

Builds a compact position lattice instead of eagerly copying every complete
segmentation path. It respects explicit apostrophe boundaries, supports an
incomplete tail, associates a cost with each edge, and materializes Top-N
paths only on request.

### 3.7 Fuzzy Model

Adds validated syllable alternatives as weighted edges. Initial and final
rules use independent configuration and penalties. Fuzzy expansion is capped
per exact edge and never expands the complete sentence through a Cartesian
product.

### 3.8 Typo Model

Remains separate from fuzzy pronunciation rules. It represents keyboard
neighbor substitutions, missing characters, duplicate characters, and common
transpositions as higher-cost edges. Phase 1 reserves this interface; later
phases may add implementations.

## 4. Core Data Contracts

The following declarations describe the contract, not final implementation
syntax.

```cpp
struct InputSnapshot {
    std::string_view raw_input;
    size_t cursor_position;
    InputMode mode;
    uint64_t revision;
};
```

`revision` allows session-local incremental state to detect append, backspace,
replacement, and reset operations.

```cpp
struct InputSpan {
    size_t raw_begin;
    size_t raw_end;
    size_t normalized_begin;
    size_t normalized_end;
};
```

Both coordinate systems are required for composition display and cursor-safe
mixed input.

```cpp
struct AnalysisEdge {
    NodeId from;
    NodeId to;
    SyllableId syllable;
    InputSpan span;
    AnalysisKind kind;
    AnalysisFlags flags;
    float cost;
};
```

Kinds include full pinyin, incomplete pinyin, jianpin, literal, number,
separator, and unknown. Flags include exact, fuzzy, typo-corrected, generated,
and explicit-boundary.

```cpp
struct AnalysisResult {
    std::string normalized_input;
    OffsetMap offset_map;
    AnalysisLattice lattice;
    std::vector<AnalysisPath> top_paths;
    bool fully_recognized;
    bool has_incomplete_tail;
    AnalysisDiagnostics diagnostics;
};
```

The lattice is the primary result. `top_paths` is an optional compatibility
view with a configured maximum size.

```cpp
class NianAnalyzer {
public:
    explicit NianAnalyzer(
        std::shared_ptr<const AnalyzerResources> resources);

    AnalysisResult Analyze(
        const InputSnapshot& input,
        const AnalyzerConfig& config,
        AnalyzerState* incremental_state = nullptr) const;
};
```

## 5. Ownership and Lifetime

### 5.1 Engine-Level Immutable Resources

`AnalyzerResources` contains the syllable inventory, compact syllable index,
fuzzy rules, typo rules, and immutable defaults. The Engine constructs it once
and shares it as `shared_ptr<const AnalyzerResources>` across sessions.

### 5.2 Session-Level Mutable State

Each Session owns an `AnalyzerState` containing the previous input revision,
normalized prefix cache, previous lattice, cursor state, and incremental
metadata. No mutable global cache is permitted.

### 5.3 Per-Request Result

`AnalysisResult` owns its normalized text, offset map, lattice, and optional
materialized paths. Downstream components consume it by const reference during
the decode cycle and do not retain views into caller-owned raw input.

## 6. Decoder Integration Boundary

The required dependency direction is:

```text
NianAnalyzer -> AnalysisResult
CandidateGenerator(AnalysisResult, Lexicon) -> CandidateLattice/DAG
Decoder(CandidateLattice/DAG) -> Hypotheses
```

During migration, an overload or adapter may build the existing DAG from an
`AnalysisResult`. Existing `decode(string)` behavior remains available as a
compatibility wrapper, but the long-term Pipeline owns the orchestration.

## 7. Performance Strategy

Analyzer cost must be independent of static lexicon size. A two-million-entry
dictionary affects Candidate Generator and Lexicon, not syllable analysis.

### 7.1 Incremental Cache

Required. Appending one character should reuse the normalized prefix and all
lattice nodes before the changed position. Backspace may restore a previous
revision or truncate cached state.

### 7.2 Pruning

Required. Exact paths receive protected capacity. Fuzzy, typo, incomplete, and
jianpin alternatives receive separate per-position budgets and a cumulative
cost threshold so correction paths cannot evict the exact path.

### 7.3 Analyzer Beam

Required only for Top-N path materialization. It remains wider and less
aggressive than Decoder beam search because lexical evidence is not yet
available.

### 7.4 Lazy Evaluation

Exact syllable edges and normalization are eager. Complete path enumeration,
fuzzy alternatives, typo alternatives, jianpin completion, and mixed-input
expansion are lazy or budgeted.

### 7.5 Allocation Control

Use stable IDs, contiguous node/edge storage, offset spans, reusable session
buffers, and arena/small-vector techniques where profiling proves useful.
Avoid substring allocation in inner loops.

### 7.6 Initial Latency Targets

Warm-state design targets:

| Operation | P95 target |
|---|---:|
| Incremental append analysis | < 0.5 ms |
| Full analysis of 20-30 input characters | < 1 ms |
| Exact syllable lattice construction | < 0.2 ms |
| Bounded fuzzy expansion | < 0.3 ms |
| Top-16 segmentation materialization | < 0.5 ms |

These are targets to validate with benchmarks, not current performance claims.

## 8. Existing-Code Migration

### Phase 1: Add NianAnalyzer Without Breaking Existing Code

- Add the analyzer contracts and independent tests.
- Wrap the current normalizer, 417-syllable inventory, and segmentation logic
  through adapters.
- Keep `nian_split` and `IPinyinSplitter` public behavior intact.
- Compare old and new segmentation through golden tests.

### Phase 2: Connect Candidate Generation and Decoder

- Candidate Generator consumes `AnalysisResult`.
- DAG construction accepts analyzer boundaries instead of rediscovering them.
- Keep existing Lexicon, DAG, Viterbi, Ranker, and UserDictionary.
- Preserve `decode(string)` through a compatibility path.
- Run new and old decode paths in shadow tests before switching Session.

### Phase 3: Remove Duplicate Splitter Implementations

- Move syllable ownership fully into Analyzer.
- Make legacy `nian_split` functions materialize Analyzer results.
- Make `IPinyinSplitter` an Analyzer adapter.
- Remove duplicate implementations only after all direct call sites and
  regression tests have migrated.

### Phase 4: Optimize the Hot Path

- Incremental lattice updates;
- compact contiguous storage;
- stable syllable IDs;
- lazy fuzzy and typo expansion;
- allocation benchmarks;
- P50/P95/P99 latency tracking;
- long-input and multi-session stress tests.

## 9. Compatibility and Non-Goals

The migration keeps:

- Lexicon interfaces during initial integration;
- existing DAG and Viterbi behavior;
- CandidateRanker;
- UserDictionary and persistence;
- public C API boundaries;
- all existing tests until equivalent analyzer tests exist.

This design does not include:

- a new static dictionary format;
- a new Decoder algorithm;
- neural ranking implementation;
- automatic Session user-learning integration;
- a full typo model in Phase 1.

## 10. Acceptance Criteria

The design is ready to enter implementation planning when:

1. NianAnalyzer has one stable input and output contract.
2. Analyzer does not depend on Lexicon, Decoder, Ranker, or UserDictionary.
3. Raw and normalized offsets are preserved.
4. Exact analysis cannot be displaced by fuzzy/typo budget pressure.
5. Old splitters have explicit adapters and deprecation stages.
6. Candidate Generator can consume the lattice without eager path explosion.
7. Session-level incremental state is isolated and reusable.
8. Existing Decoder, Ranker, Lexicon, and UserDictionary remain migratable
   without a full rewrite.

