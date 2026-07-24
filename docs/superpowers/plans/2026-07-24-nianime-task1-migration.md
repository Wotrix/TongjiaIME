# NianIME Core Task1 Migration Completion Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make the NianIME analyzer-to-decoder candidate pipeline the runtime Session path while preserving the C API and InlinePreedit compatibility.

**Architecture:** CandidatePipeline owns orchestration of Analyzer, CandidateGenerator, CandidatePool, and DecoderAdapter. Session owns composition and calls that pipeline; only compatibility DTO conversion remains at Session/C API boundaries. engine::IDict is the one static-dictionary contract, implemented by LexiconDict and used by the old source-only dictionary adapter.

**Tech Stack:** C++17, CMake 3.25, existing custom C++ test runner, CTest, Debug and Release Ninja builds.

## Global Constraints

- Preserve every C API signature and ABI.
- Preserve engine::InlinePreedit and input::pinyin::IPinyinEngine.
- Do not add AI, cloud, network, N-gram, or language-model work.
- Do not remove functional legacy splitter or fuzzy implementations.
- Session candidate generation calls CandidatePipeline only.
- engine::IDict, engine::DictEntry, and engine::DictResult are the one static-dictionary contract.
- Source comments and project documentation contain none of the retired legacy-origin labels.
- The existing test target keeps assertions active in Debug and Release.

---

## File Structure

| File | Responsibility after migration |
| --- | --- |
| src/input/pipeline/candidate_pipeline.{h,cpp} | New orchestrator for the sole runtime candidate path. |
| src/input/candidate/candidate_generator.{h,cpp} | Generate arcs through engine::IDict, not LexiconDict. |
| src/input/lexicon/dictionary.{h,cpp} | Production engine::IDict and text dictionary loading. |
| src/input/dictionary/interface.h | Deprecated source-only compatibility dictionary interface. |
| src/input/dictionary/static_dict.cpp | Adapter from the compatibility interface to engine::IDict. |
| src/core/engine.{h,cpp} | Shared canonical dictionary and analyzer resources. |
| src/core/session.{h,cpp} | Composition, current candidates, selection, and CandidatePipeline. |
| src/c_api/nian_ime_api.cpp | Existing ABI and candidate serialization. |
| docs/ARCHITECTURE.md | NianIME ownership and runtime flow. |

## Task 1: Converge static dictionary lookup behind engine::IDict

**Files:**
- Modify: src/engine/nian_dict.h
- Modify: src/input/lexicon/dictionary.h
- Modify: src/input/lexicon/dictionary.cpp
- Modify: src/input/candidate/candidate_generator.h
- Modify: src/input/candidate/candidate_generator.cpp
- Modify: src/input/dictionary/interface.h
- Modify: src/input/dictionary/static_dict.cpp
- Modify: tests/unit/test_lexicon.cpp
- Create: tests/unit/test_dictionary_compat.cpp
- Modify: tests/CMakeLists.txt
- Modify: tests/unit/test_main.cpp

**Interfaces:**
- Consumes: engine::IDict::open(), search_exact(), search_prefix(), and search_jianpin().
- Produces: candidate::GenerateCandidates(const analyzer::AnalysisResult&, const engine::IDict&, CandidateGeneratorConfig) and a compatibility IDictionary adapter with no data store of its own.

- [ ] **Step 1: Write failing LexiconDict and legacy-adapter tests**

Add this test to tests/unit/test_lexicon.cpp and register it:

~~~
void test_lexicon_dict_open_loads_text_file() {
    nian::input::lexicon::LexiconDict dict;
    assert(dict.open(std::string(NIAN_TEST_DATA_DIR) + "/core.dict"));
    const auto result = dict.search_exact("nihao");
    assert(!result.entries.empty());
    assert(result.entries.front().word == "你好");
    std::printf("[  OK  ] lexicon_dict_open_loads_text_file\n");
}
~~~

Create tests/unit/test_dictionary_compat.cpp:

~~~
#include "input/dictionary/interface.h"

#include <cassert>
#include <cstdio>
#include <string>
#include <vector>

void test_legacy_static_dictionary_adapter() {
    nian::input::IDictionary* dictionary = nian::input::CreateStaticDict();
    assert(dictionary != nullptr);
    const std::string path = std::string(NIAN_TEST_DATA_DIR) + "/core.dict";
    assert(dictionary->Load(path.data(), path.size()) == nian::base::kOk);

    std::vector<nian::input::DictEntry> entries;
    assert(dictionary->LookupExact("nihao", entries) == nian::base::kOk);
    assert(!entries.empty());
    assert(entries.front().word == "你好");

    nian::input::DestroyStaticDict(dictionary);
    std::printf("[  OK  ] legacy_static_dictionary_adapter\n");
}
~~~

Add CreateStaticDict()/DestroyStaticDict() declarations to interface.h, add the test source to tests/CMakeLists.txt, and register the test in test_main.cpp.

- [ ] **Step 2: Run the tests and verify the first one fails**

Run:

~~~powershell
& '.\build_task1\tests\Debug\nian_tests.exe'
~~~

Expected: lexicon_dict_open_loads_text_file fails because LexiconDict::open(path) currently discards path and leaves its trie empty.

- [ ] **Step 3: Implement the production LexiconDict loader**

In src/input/lexicon/dictionary.cpp, include input/lexicon/loader.h and replace open() with:

~~~cpp
bool LexiconDict::open(const std::string& path) {
    if (path.empty()) {
        opened_ = true;
        return true;
    }

    const LoadResult loaded = load_text_dict(path);
    if (!loaded.errors.empty() && loaded.entries.empty()) {
        opened_ = false;
        return false;
    }

    LexTrie next;
    for (const WordEntry& entry : loaded.entries) {
        next.insert(entry);
    }
    trie_ = std::move(next);
    opened_ = true;
    return true;
}
~~~

Preserve open("") because existing tests manually insert into a LexiconDict trie.

- [ ] **Step 4: Decouple CandidateGenerator from a concrete lexicon**

Change src/input/candidate/candidate_generator.h to include engine/nian_dict.h and declare:

~~~cpp
CandidateList GenerateCandidates(
    const analyzer::AnalysisResult& analysis,
    const engine::IDict& dictionary,
    const CandidateGeneratorConfig& config = CandidateGeneratorConfig{});
~~~

Make the matching cpp definition accept engine::IDict and replace every lexicon.search_exact/search_prefix call with dictionary.search_exact/search_prefix. Do not change candidate ordering or pruning rules.

- [ ] **Step 5: Implement the source-only dictionary adapter**

Keep input::IDictionary as a deprecated compatibility surface. Implement StaticDictAdapter in static_dict.cpp:

~~~cpp
class StaticDictAdapter final : public IDictionary {
public:
    Status Load(const char* path, size_t path_len) override {
        if (path == nullptr && path_len != 0) return base::kInvalidParam;
        dictionary_ = std::make_unique<lexicon::LexiconDict>();
        const std::string value =
            path == nullptr ? std::string{} : std::string(path, path_len);
        return dictionary_->open(value) ? base::kOk : base::kEngineError;
    }

    Status Lookup(std::string_view pinyin,
                  std::vector<DictEntry>& out,
                  size_t max_results) override {
        if (!dictionary_) return base::kEngineError;
        return Copy(dictionary_->search_prefix(
            std::string(pinyin), static_cast<uint32_t>(max_results)), out);
    }

    Status LookupExact(std::string_view pinyin,
                       std::vector<DictEntry>& out) override {
        if (!dictionary_) return base::kEngineError;
        return Copy(dictionary_->search_exact(std::string(pinyin)), out);
    }

    Status UpdateFrequency(std::string_view, uint32_t) override {
        return base::kEngineError;
    }
private:
    static Status Copy(const engine::DictResult& source,
                       std::vector<DictEntry>& out);
    std::unique_ptr<engine::IDict> dictionary_;
};
~~~

Copy() clears out, maps word and frequency from every engine::DictEntry, and returns base::kOk. CreateStaticDict() returns new StaticDictAdapter; DestroyStaticDict() deletes it. No second lookup container is permitted.

- [ ] **Step 6: Build, run, and commit dictionary convergence**

Run:

~~~powershell
& 'E:\Software\DeveloperTools\IDE\Visual Studio\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe' --build build_task1 --config Debug --target nian_tests --parallel
& '.\build_task1\tests\Debug\nian_tests.exe'
~~~

Expected: both new dictionary tests print [  OK  ] and all registered Debug tests pass.

Commit:

~~~powershell
git add src/engine/nian_dict.h src/input/lexicon/dictionary.h src/input/lexicon/dictionary.cpp src/input/candidate/candidate_generator.h src/input/candidate/candidate_generator.cpp src/input/dictionary/interface.h src/input/dictionary/static_dict.cpp tests/CMakeLists.txt tests/unit/test_lexicon.cpp tests/unit/test_dictionary_compat.cpp tests/unit/test_main.cpp
git commit -m "refactor: converge dictionary lookup behind IDict"
~~~

## Task 2: Add the runtime CandidatePipeline

**Files:**
- Create: src/input/pipeline/candidate_pipeline.h
- Create: src/input/pipeline/candidate_pipeline.cpp
- Modify: CMakeLists.txt
- Create: tests/unit/test_candidate_pipeline.cpp
- Modify: tests/CMakeLists.txt
- Modify: tests/unit/test_main.cpp

**Interfaces:**
- Consumes: analyzer::NianAnalyzer, engine::IDict, candidate::GenerateCandidates, decoder::DecoderAdapter, ranker::CandidateRanker.
- Produces: pipeline::CandidatePipeline::Process(const analyzer::InputSnapshot&, size_t) const returning candidate::CandidateList.

- [ ] **Step 1: Write the failing Pipeline test**

Create tests/unit/test_candidate_pipeline.cpp:

~~~cpp
#include "input/analyzer/resources.h"
#include "input/lexicon/dictionary.h"
#include "input/lexicon/word_entry.h"
#include "input/pipeline/candidate_pipeline.h"
#include "input/ranker/ranker.h"

#include <cassert>
#include <cstdio>

void test_candidate_pipeline_nihao() {
    nian::input::lexicon::LexiconDict dictionary;
    assert(dictionary.open(""));
    dictionary.trie().insert(
        nian::input::lexicon::WordEntry("你好", {"ni", "hao"}, 100000));

    const nian::input::ranker::CandidateRanker ranker;
    nian::input::pipeline::CandidatePipeline pipeline(
        nian::input::analyzer::CreateDefaultAnalyzerResources(), dictionary, ranker);
    const auto result = pipeline.Process({"nihao"}, 5);

    assert(!result.empty());
    assert(result.front().word == "你好");
    std::printf("[  OK  ] candidate_pipeline_nihao\n");
}
~~~

Add it to tests/CMakeLists.txt and test_main.cpp.

- [ ] **Step 2: Verify the missing component fails to compile**

Run:

~~~powershell
& 'E:\Software\DeveloperTools\IDE\Visual Studio\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe' --build build_task1 --config Debug --target nian_tests --parallel
~~~

Expected: compilation fails because input/pipeline/candidate_pipeline.h does not exist.

- [ ] **Step 3: Define and implement the single orchestration point**

Create src/input/pipeline/candidate_pipeline.h with:

~~~cpp
namespace nian::input::pipeline {

class CandidatePipeline {
public:
    CandidatePipeline(std::shared_ptr<const analyzer::AnalyzerResources> resources,
                      const engine::IDict& dictionary,
                      const ranker::CandidateRanker& ranker,
                      analyzer::AnalyzerConfig analyzer_config = {},
                      candidate::CandidateGeneratorConfig generator_config = {},
                      decoder::DecoderAdapterConfig decoder_config = {});

    candidate::CandidateList Process(const analyzer::InputSnapshot& input,
                                     size_t top_k) const;

private:
    analyzer::NianAnalyzer analyzer_;
    const engine::IDict* dictionary_;
    analyzer::AnalyzerConfig analyzer_config_;
    candidate::CandidateGeneratorConfig generator_config_;
    decoder::DecoderAdapter decoder_adapter_;
};

} // namespace nian::input::pipeline
~~~

Implement Process() in candidate_pipeline.cpp:

~~~cpp
candidate::CandidateList CandidatePipeline::Process(
    const analyzer::InputSnapshot& input,
    size_t top_k) const {
    if (dictionary_ == nullptr || !dictionary_->is_open() || top_k == 0) {
        return {};
    }
    const analyzer::AnalysisResult analysis =
        analyzer_.Analyze(input, analyzer_config_);
    const candidate::CandidateList generated =
        candidate::GenerateCandidates(analysis, *dictionary_, generator_config_);
    const decoder::CandidatePool pool =
        decoder_adapter_.BuildPool(analysis, generated);
    return decoder_adapter_.Decode(analysis, pool, top_k);
}
~~~

Initialize all members in the constructor and add candidate_pipeline.cpp to nian_core in CMakeLists.txt.

- [ ] **Step 4: Build, run, and commit the Pipeline component**

Run:

~~~powershell
& 'E:\Software\DeveloperTools\IDE\Visual Studio\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe' --build build_task1 --config Debug --target nian_tests --parallel
& '.\build_task1\tests\Debug\nian_tests.exe'
~~~

Expected: candidate_pipeline_nihao and previous analyzer/decoder integration tests pass.

Commit:

~~~powershell
git add CMakeLists.txt src/input/pipeline/candidate_pipeline.h src/input/pipeline/candidate_pipeline.cpp tests/CMakeLists.txt tests/unit/test_candidate_pipeline.cpp tests/unit/test_main.cpp
git commit -m "refactor: add candidate pipeline orchestrator"
~~~

## Task 3: Route Engine, Session, and C API through CandidatePipeline

**Files:**
- Modify: src/core/engine.h
- Modify: src/core/engine.cpp
- Modify: src/core/session.h
- Modify: src/core/session.cpp
- Modify: src/c_api/nian_ime_api.cpp
- Modify: tests/unit/test_c_api.cpp
- Create: tests/unit/test_session_pipeline.cpp
- Modify: tests/CMakeLists.txt
- Modify: tests/unit/test_main.cpp

**Interfaces:**
- Consumes: Engine::GetDictionary(), Engine::GetAnalyzerResources(), CandidatePipeline, and UserDictionary.
- Produces: the same Session/C API methods, with candidates and selection supplied by CandidatePipeline.

- [ ] **Step 1: Add failing Session tests**

Create tests/unit/test_session_pipeline.cpp:

~~~cpp
#include "core/engine.h"
#include "core/session.h"

#include <cassert>
#include <cstdio>
#include <string>
#include <vector>

void test_session_generates_pipeline_candidates() {
    nian::core::EngineConfig config;
    config.enable_ai = false;
    nian::core::Engine* engine = nian::core::Engine::GetInstance();
    assert(engine->Init(config) == nian::base::kOk);

    nian::core::Session session(*engine);
    assert(session.Init() == nian::base::kOk);
    std::string composition;
    std::vector<nian::input::Candidate> candidates;
    for (const char character : std::string("nihao")) {
        assert(session.HandleKey(static_cast<uint32_t>(character), 0,
               composition, candidates) == nian::base::kOk);
    }

    assert(composition == "nihao");
    assert(!candidates.empty());
    assert(candidates.front().text == "你好");
    engine->Shutdown();
    std::printf("[  OK  ] session_generates_pipeline_candidates\n");
}

void test_session_commits_selected_pipeline_candidate() {
    nian::core::EngineConfig config;
    config.enable_ai = false;
    nian::core::Engine* engine = nian::core::Engine::GetInstance();
    assert(engine->Init(config) == nian::base::kOk);

    nian::core::Session session(*engine);
    assert(session.Init() == nian::base::kOk);
    std::string composition;
    std::vector<nian::input::Candidate> candidates;
    for (const char character : std::string("nihao")) {
        assert(session.HandleKey(static_cast<uint32_t>(character), 0,
               composition, candidates) == nian::base::kOk);
    }

    assert(session.CommitCandidate(0) == nian::base::kOk);
    assert(session.GetContext()->GetCommittedText() == "你好");
    assert(session.GetContext()->GetComposition().empty());
    engine->Shutdown();
    std::printf("[  OK  ] session_commits_selected_pipeline_candidate\n");
}
~~~

Add the source to tests/CMakeLists.txt and register both functions.

- [ ] **Step 2: Verify current Session behavior fails**

Run:

~~~powershell
& 'E:\Software\DeveloperTools\IDE\Visual Studio\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe' --build build_task1 --config Debug --target nian_tests --parallel
& '.\build_task1\tests\Debug\nian_tests.exe'
~~~

Expected: the candidate assertion fails because old Session returns Context::GetCandidates() without filling it; the commit assertion fails because old CommitCandidate() ignores its index.

- [ ] **Step 3: Give Engine canonical shared resources**

Add these methods and members to Engine:

~~~cpp
std::shared_ptr<engine::IDict> GetDictionary() const;
std::shared_ptr<const input::analyzer::AnalyzerResources> GetAnalyzerResources() const;

std::shared_ptr<engine::IDict> dictionary_;
std::shared_ptr<const input::analyzer::AnalyzerResources> analyzer_resources_;
~~~

In Engine::Init(), make an embedded dictionary the default using:

~~~cpp
dictionary_ = std::shared_ptr<engine::IDict>(
    engine::CreateDictEmbedded(), engine::DestroyDict);
dictionary_->open("");
analyzer_resources_ = input::analyzer::CreateDefaultAnalyzerResources();
~~~

When config.dict_path is non-empty, instead construct a shared lexicon::LexiconDict, call open(config.dict_path), and return base::kEngineError if it fails. Reset both members in Shutdown().

- [ ] **Step 4: Replace Session candidate logic without changing method signatures**

Add explicit Session(Engine&) and retain the existing default constructor by delegating to Engine::GetInstance(). Replace pinyin_engine_ and the legacy candidate ranker field with:

~~~cpp
Engine* engine_ = nullptr;
std::unique_ptr<input::userdict::UserDictionary> user_dictionary_;
std::unique_ptr<input::ranker::CandidateRanker> ranker_;
std::unique_ptr<input::pipeline::CandidatePipeline> pipeline_;
std::string composition_;
input::candidate::CandidateList pipeline_candidates_;
~~~

In Init(), create Context, UserDictionary, CandidateRanker(user_dictionary_.get()), and CandidatePipeline from Engine resources. In HandleKey(), append lowercase ASCII letters to composition_, remove one byte for keycode 0x08, and ignore every other key as the previous IPinyinEngine did. Then call:

~~~cpp
pipeline_candidates_ = pipeline_->Process({composition_}, 8);
~~~

Map each modern candidate to the existing input::Candidate DTO, call Context::SetCandidates(), and return that compatibility vector. Do not call IPinyinEngine or ICandidateRanker from HandleKey().

In CommitCandidate(), reject invalid index with base::kInvalidParam. For a valid index, commit word through Context, call user_dictionary_->learn(word, pinyin), clear composition_, pipeline_candidates_, and Context candidates.

- [ ] **Step 5: Keep the C API ABI while passing an actual Engine**

In nian_session_create(), validate engine, cast it to core::Engine*, reject an uninitialized engine with NIAN_ERROR_NOT_INITIALIZED, and construct new core::Session(*core_engine). Keep the function signature unchanged.

Extend test_c_api_handle_key() to send n, i, h, a, o, then assert cand_len > 0 and candidates contains "你好". Add test_c_api_commit_candidate() that enters the same input and asserts nian_session_commit_candidate(session, 0) == NIAN_OK.

- [ ] **Step 6: Build, run, and commit the runtime migration**

Run:

~~~powershell
& 'E:\Software\DeveloperTools\IDE\Visual Studio\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe' --build build_task1 --config Debug --target nian_tests --parallel
& '.\build_task1\tests\Debug\nian_tests.exe'
~~~

Expected: both session pipeline tests and C API candidate/commit tests pass; IPinyinEngine, Context, and InlinePreedit tests still pass independently.

Commit:

~~~powershell
git add src/core/engine.h src/core/engine.cpp src/core/session.h src/core/session.cpp src/c_api/nian_ime_api.cpp tests/CMakeLists.txt tests/unit/test_session_pipeline.cpp tests/unit/test_c_api.cpp tests/unit/test_main.cpp
git commit -m "refactor: route sessions through candidate pipeline"
~~~

## Task 4: Retire empty modules and remove legacy-source identifiers

**Files:**
- Delete: src/input/candidate/generator.cpp
- Delete: src/input/candidate/merger.cpp
- Delete: src/input/dictionary/user_dict.cpp
- Delete: src/input/pinyin/fuzzy_match.cpp
- Delete: src/input/pinyin/syllable.cpp
- Modify: CMakeLists.txt
- Modify: src/engine/nian_split.cpp
- Modify: src/engine/nian_direct.h
- Modify: src/input/pinyin/engine.h
- Modify: src/input/pinyin/engine.cpp
- Modify: src/input/context.h
- Modify: docs/ARCHITECTURE.md
- Modify: docs/development-record.md
- Create: tests/unit/test_legacy_boundaries.cpp
- Modify: tests/CMakeLists.txt
- Modify: tests/unit/test_main.cpp

**Interfaces:**
- Consumes: retained IPinyinEngine, IContext, and InlinePreedit test contracts.
- Produces: no compiled empty module, compatibility-only documentation for retained legacy APIs, and no prohibited identifiers in source comments or project documentation.

- [ ] **Step 1: Add a retained-compatibility boundary test**

Create tests/unit/test_legacy_boundaries.cpp:

~~~cpp
#include "input/pinyin/engine.h"

#include <cassert>
#include <cstdio>

void test_legacy_pinyin_engine_compatibility_boundary() {
    nian::input::pinyin::IPinyinEngine* engine =
        nian::input::pinyin::CreatePinyinEngine(
            nian::input::pinyin::PinyinScheme::Quanpin);
    assert(engine != nullptr);
    assert(engine->HandleKey('n', 'n'));
    assert(engine->HandleKey('i', 'i'));
    assert(engine->GetPinyinString() == "ni");
    nian::input::pinyin::DestroyPinyinEngine(engine);
    std::printf("[  OK  ] legacy_pinyin_engine_compatibility_boundary\n");
}
~~~

Add and register the test.

- [ ] **Step 2: Delete only confirmed-empty translation units**

Remove the five listed files and remove their entries from target_sources(nian_core) in CMakeLists.txt. Retain input/pinyin/fuzzy/fuzzy_match.cpp, input/pinyin/splitter/splitter.cpp, engine/nian_split.cpp, engine/nian_direct.cpp, input/context.cpp, and input/candidate/traditional_ranker.cpp.

- [ ] **Step 3: Mark remaining old modules as compatibility-only**

Update leading comments in input/pinyin/engine.h/.cpp and input/context.h to state that these are compatibility APIs and are not the NianIME Session candidate path. Rewrite the leading comments in engine/nian_split.cpp and engine/nian_direct.h in NianIME terms. Do not rename public types, namespaces, methods, or files.

- [ ] **Step 4: Rewrite the architecture and development documentation**

Replace external-reference material in docs/ARCHITECTURE.md with this runtime diagram:

~~~text
Session / C API
    -> CandidatePipeline
    -> NianAnalyzer
    -> CandidateGenerator (engine::IDict)
    -> CandidatePool
    -> DecoderAdapter / CandidateRanker
~~~

State that InlinePreedit, IPinyinEngine, Context, old splitter, and old fuzzy matcher are compatibility-only. In docs/development-record.md, rewrite historical extraction language as NianIME migration history without prohibited identifiers.

- [ ] **Step 5: Search, build, test, and commit cleanup**

Set the pattern without storing a retired label verbatim in this plan, then run:

~~~powershell
$legacyOriginPattern = [string]::Concat([char]0x6C34, [char]0x6749, '|S', 'huishan|s', 'huishan|M', 'etasequoia|m', 'etasequoia')
Get-ChildItem src,include,docs -Recurse -File | Select-String -Pattern $legacyOriginPattern
& 'E:\Software\DeveloperTools\IDE\Visual Studio\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe' --build build_task1 --config Debug --target nian_tests --parallel
& '.\build_task1\tests\Debug\nian_tests.exe'
~~~

Expected: the search emits no result and all compatibility tests pass.

Commit:

~~~powershell
git add CMakeLists.txt src/engine/nian_split.cpp src/engine/nian_direct.h src/input/pinyin/engine.h src/input/pinyin/engine.cpp src/input/context.h docs/ARCHITECTURE.md docs/development-record.md tests/CMakeLists.txt tests/unit/test_legacy_boundaries.cpp tests/unit/test_main.cpp
git rm src/input/candidate/generator.cpp src/input/candidate/merger.cpp src/input/dictionary/user_dict.cpp src/input/pinyin/fuzzy_match.cpp src/input/pinyin/syllable.cpp
git commit -m "refactor: retire legacy stubs and document compatibility"
~~~

## Task 5: Verify and record Task1 completion

**Files:**
- Modify: docs/development-record.md

**Interfaces:**
- Consumes: the completed migration while preserving C API and InlinePreedit behavior.
- Produces: verified Debug/Release evidence for the Task1 migration record.

- [ ] **Step 1: Clean-build Debug and run CTest**

Run:

~~~powershell
& 'E:\Software\DeveloperTools\IDE\Visual Studio\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe' --build build_task1 --config Debug --clean-first --parallel
& 'E:\Software\DeveloperTools\IDE\Visual Studio\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe' --test-dir build_task1 -C Debug --output-on-failure
~~~

Expected: build exit code 0 and 100% CTest pass.

- [ ] **Step 2: Clean-build Release and run CTest**

Run:

~~~powershell
& 'E:\Software\DeveloperTools\IDE\Visual Studio\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe' --build build_task1 --config Release --clean-first --parallel
& 'E:\Software\DeveloperTools\IDE\Visual Studio\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe' --test-dir build_task1 -C Release --output-on-failure
~~~

Expected: build exit code 0 and 100% CTest pass.

- [ ] **Step 3: Verify cleanup and record exact verification output**

Set the same scan pattern, then run:

~~~powershell
$legacyOriginPattern = [string]::Concat([char]0x6C34, [char]0x6749, '|S', 'huishan|s', 'huishan|M', 'etasequoia|m', 'etasequoia')
Get-ChildItem src,include,docs -Recurse -File | Select-String -Pattern $legacyOriginPattern
git diff --check
git status --short
~~~

Expected: no prohibited identifier matches, no whitespace errors, and no unexpected changes. Append the exact Debug/Release build and CTest summaries to docs/development-record.md.

- [ ] **Step 4: Commit the verification record**

~~~powershell
git add docs/development-record.md
git commit -m "docs: record Task1 migration verification"
~~~

## Plan Self-Review

- Spec coverage: Task 1 converges dictionaries; Task 2 introduces the sole orchestrator; Task 3 migrates Session/C API; Task 4 removes empty modules and prohibited identifiers; Task 5 proves Debug/Release completion.
- Completeness scan: no unresolved marker, deferred implementation step, or unspecified test action remains.
- Type consistency: CandidatePipeline returns candidate::CandidateList; Session adapts only at the compatibility boundary; CandidateGenerator consumes engine::IDict throughout.
