// nian-ime-core/src/voice/input_integrator.cpp
#include "voice/input_integrator.h"
#include "base/logger.h"

namespace nian::voice {

InputIntegrator::InputIntegrator(input::IContext* context, input::ICandidateRanker* ranker)
    : context_(context), ranker_(ranker) {
    (void)context;
}

Status InputIntegrator::CommitRecognitionResult(
    const char* text, size_t len, CommitStrategy strategy) {
    NIAN_LOG_INFO("InputIntegrator::CommitRecognitionResult called");

    if (!context_) return base::kNotInitialized;

    switch (strategy) {
        case CommitStrategy::DirectCommit:
            return context_->CommitText(std::string_view(text, len));

        case CommitStrategy::AsCandidate: {
            input::Candidate cand;
            cand.text = std::string(text, len);
            cand.source = input::CandidateSource::CloudSuggestion;
            cand.score = 0.9f;
            std::vector<input::Candidate> cands = { cand };
            context_->SetCandidates(std::move(cands));
            return base::kOk;
        }

        case CommitStrategy::PreEdit:
            context_->ClearComposition();
            for (size_t i = 0; i < len; ++i) {
                context_->AppendComposition(text[i]);
            }
            return base::kOk;
    }
    return base::kInvalidParam;
}

Status InputIntegrator::Cancel() {
    if (context_) context_->ClearComposition();
    return base::kOk;
}

} // namespace nian::voice
