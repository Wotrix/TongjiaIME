# NianIME Core Task1 Migration Completion Design

**Status:** Approved for implementation  
**Date:** 2026-07-24  
**Scope:** Complete the runtime migration from compatibility modules to the NianIME candidate pipeline. No AI, cloud, or N-gram work is included.

## Objective

Task1 is a migration, not a rewrite. Preserve the existing C API and the
`InlinePreedit` compatibility entry point while making this the only internal
candidate-generation path:

```text
NianAnalyzer -> CandidateGenerator -> CandidatePool -> DecoderAdapter
```

Compatibility modules may remain, but they must not determine candidates for a
`Session`.

## Architecture Decision

### Runtime path

Add an owning `CandidatePipeline` component. It receives raw composition text,
an `engine::IDict`, and a `CandidateRanker`; it calls the analyzer, candidate
generator, pool builder, and decoder adapter in order. It returns the modern
`input::candidate::CandidateList`.

`Session` owns composition and the currently displayed modern candidates. Its
`HandleKey()` calls `CandidatePipeline`; `CommitCandidate()` commits the chosen
candidate and records it through the existing `UserDictionary`. The C API
continues to expose its current text buffers and adapts the modern candidates
at that boundary.

`IPinyinEngine`, `Context`, and `InlinePreedit` remain source-compatible
compatibility facilities. `Session` no longer relies on `IPinyinEngine` or the
legacy candidate ranker to generate candidates. `InlinePreedit` may continue to
query its injected dictionary directly because it is an explicit compatibility
entry point rather than the NianIME runtime pipeline.

### Dictionary convergence

`nian::engine::IDict`, `DictEntry`, and `DictResult` are the single static
dictionary contract for Task1. `LexiconDict` remains its production
implementation and must make `open(path)` load text entries through the
existing loader.

The old `nian::input::IDictionary` / `StaticDict` surface becomes a deprecated
adapter over `engine::IDict`; it must not maintain a second lookup store or a
second data contract. `UserDictionary` remains a personalization store, not a
second static lexicon interface. It is used by the existing modern ranker and
by committed selections.

### Retained compatibility modules

- `engine::InlinePreedit`, `engine::nian_split`, and the embedded dictionary;
- `input::pinyin::IPinyinEngine`, legacy splitter, and legacy fuzzy matcher;
- `input::IContext` and the legacy candidate ranker adapter.

These modules are explicitly documented as compatibility-only and are not
called by the `Session` candidate path.

### Removal of empty modules

Remove empty translation units from the build and repository after confirming
they have no call sites: legacy candidate generator/merger stubs, the empty
dictionary user stub, and empty pinyin compatibility translation units. Do not
remove functional legacy splitter or fuzzy implementations in Task1.

## Files in Scope

Required implementation changes:

- `src/input/pipeline/candidate_pipeline.h` and `.cpp` (new);
- `src/core/engine.h` and `.cpp`;
- `src/core/session.h` and `.cpp`;
- `src/c_api/nian_ime_api.cpp`;
- `src/input/candidate/candidate_generator.h` and `.cpp`;
- `src/engine/nian_dict.h`;
- `src/input/lexicon/dictionary.h` and `.cpp`;
- `src/input/dictionary/interface.h` and `static_dict.cpp`;
- `CMakeLists.txt` and affected test registration;
- unit and C API tests for pipeline-backed session behavior;
- architecture and development documentation, plus source comments containing
  legacy project-source identifiers.

## Non-goals

- no AI or network capability;
- no cloud service or remote model;
- no N-gram or language-model work;
- no removal of the public C API or `InlinePreedit`;
- no redesign of legacy splitter/fuzzy behavior.

## Acceptance Criteria

1. A `Session` obtains candidates only through `CandidatePipeline`.
2. A C API session returns pipeline-generated candidates and can commit a
   selected candidate without changing its ABI.
3. `CandidateGenerator` consumes the single `engine::IDict` contract rather
   than `LexiconDict` directly.
4. `LexiconDict::open(path)` loads existing text dictionary data.
5. The old static dictionary interface delegates to the core dictionary
   contract; no second static dictionary storage remains.
6. Empty modules do not remain in the build.
7. Source comments and project documentation contain no `水杉`, `Shuishan`, or
   `Metasequoia` identifiers.
8. Debug and Release builds and CTest pass, with end-to-end tests covering
   pipeline candidate generation, selection, and the preserved C API entry.
