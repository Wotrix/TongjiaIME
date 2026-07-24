// nian-ime-core/src/core/session.cpp
#include "core/session.h"
#include "input/context.h"
#include "input/pinyin/engine.h"
#include "input/candidate/interface.h"
#include "base/logger.h"

namespace nian::core {

Session::Session() = default;
Session::~Session() = default;

Status Session::Init() {
    NIAN_LOG_INFO("Session::Init called");

    context_.reset(input::CreateContext());
    pinyin_engine_.reset(input::pinyin::CreatePinyinEngine(input::pinyin::PinyinScheme::Quanpin));
    ranker_.reset(input::CreateTraditionalRanker());

    return base::kOk;
}

Status Session::HandleKey(
    uint32_t keycode, uint32_t modifiers,
    std::string& out_composition,
    std::vector<input::Candidate>& out_candidates) {
    NIAN_LOG_INFO("Session::HandleKey called");
    (void)modifiers;

    if (!context_ || !pinyin_engine_) return base::kNotInitialized;

    char ascii = static_cast<char>(keycode);
    pinyin_engine_->HandleKey(keycode, ascii);

    out_composition = std::string(pinyin_engine_->GetPinyinString());
    out_candidates = context_->GetCandidates();

    return base::kOk;
}

Status Session::CommitCandidate(size_t index) {
    (void)index;
    NIAN_LOG_INFO("Session::CommitCandidate called");
    return base::kOk;
}

} // namespace nian::core
