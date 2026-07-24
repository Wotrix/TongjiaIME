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
