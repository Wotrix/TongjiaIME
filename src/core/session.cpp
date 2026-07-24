// nian-ime-core/src/core/session.cpp
#include "core/session.h"
#include "core/engine.h"
#include "input/context.h"
#include "input/pinyin/engine.h"
#include "input/candidate/interface.h"
#include "input/pipeline/candidate_pipeline.h"
#include "input/ranker/ranker.h"
#include "input/userdict/user_dictionary.h"
#include "input/analyzer/analyzer.h"
#include "base/logger.h"

namespace nian::core {

Session::Session() : Session(*Engine::GetInstance()) {}
Session::~Session() = default;

Session::Session(Engine& engine) : engine_(&engine) {}

Status Session::Init() {
    NIAN_LOG_INFO("Session::Init called");

    if (!engine_ || !engine_->IsInitialized()) return base::kNotInitialized;

    auto dict = engine_->GetDictionary();
    auto resources = engine_->GetAnalyzerResources();
    if (!dict || !dict->is_open() || !resources) return base::kNotInitialized;

    context_.reset(input::CreateContext());
    user_dictionary_ = std::make_unique<input::userdict::UserDictionary>();
    ranker_ = std::make_unique<input::ranker::CandidateRanker>(user_dictionary_.get());
    pipeline_ = std::make_unique<input::pipeline::CandidatePipeline>(
        resources, *dict, *ranker_);

    return base::kOk;
}

Status Session::HandleKey(
    uint32_t keycode, uint32_t modifiers,
    std::string& out_composition,
    std::vector<input::Candidate>& out_candidates) {
    NIAN_LOG_INFO("Session::HandleKey called");
    (void)modifiers;

    if (!context_ || !pipeline_) return base::kNotInitialized;

    char ch = static_cast<char>(keycode);
    if (ch == 0x08) {
        if (!composition_.empty()) {
            composition_.pop_back();
        }
    } else if (ch >= 'a' && ch <= 'z') {
        composition_.push_back(ch);
    } else {
        // Pass through to legacy engine for non-pinyin keys
        return base::kOk;
    }

    if (composition_.empty()) {
        pipeline_candidates_.clear();
        context_->SetCandidates({});
        out_composition.clear();
        return base::kOk;
    }

    pipeline_candidates_ = pipeline_->Process({composition_}, 8);

    std::vector<input::Candidate> mapped;
    mapped.reserve(pipeline_candidates_.size());
    for (const auto& pc : pipeline_candidates_) {
        mapped.push_back({pc.word, input::CandidateSource::StaticDict,
                          pc.frequency, static_cast<float>(pc.score)});
    }
    context_->SetCandidates(mapped);

    out_composition = composition_;
    out_candidates = context_->GetCandidates();

    return base::kOk;
}

Status Session::CommitCandidate(size_t index) {
    NIAN_LOG_INFO("Session::CommitCandidate called");

    if (!context_ || !user_dictionary_) return base::kNotInitialized;
    if (index >= pipeline_candidates_.size()) return base::kInvalidParam;

    const auto& selected = pipeline_candidates_[index];
    context_->CommitText(selected.word);
    user_dictionary_->learn(selected.word, selected.pinyin);
    composition_.clear();
    pipeline_candidates_.clear();
    context_->SetCandidates({});

    return base::kOk;
}

} // namespace nian::core
