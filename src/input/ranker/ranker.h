// nian-ime-core/src/input/ranker/ranker.h
// Post-decoder candidate ranking interface

#ifndef NIAN_INPUT_RANKER_RANKER_H_
#define NIAN_INPUT_RANKER_RANKER_H_

#include "input/ranker/candidate_score.h"
#include "input/ranker/feature_extractor.h"
#include "input/ranker/unified_ranker.h"

#include <memory>
#include <vector>

namespace nian::input::userdict {
class IUserDictionary;
}
namespace nian::input::language {
class ILanguageModel;
struct LanguageContext;
}

namespace nian::input::ranker {

class CandidateRanker {
public:
    explicit CandidateRanker(RankingWeights weights = {});
    CandidateRanker(const userdict::IUserDictionary* user_dictionary,
                    RankingWeights weights = {});
    CandidateRanker(const language::ILanguageModel* language_model,
                    RankingWeights weights = {});
    CandidateRanker(const userdict::IUserDictionary* user_dictionary,
                    const language::ILanguageModel* language_model,
                    RankingWeights weights = {});

    // Scores and stably sorts a copy of decoder candidates.
    std::vector<Candidate> rank(const std::vector<Candidate>& candidates) const;
    std::vector<Candidate> rank(
        const std::vector<Candidate>& candidates,
        const language::LanguageContext& context) const;

    // Exposed for diagnostics and future composition with additional models.
    CandidateScore score(const Candidate& candidate) const;
    CandidateScore score(
        const Candidate& candidate,
        const language::LanguageContext& context) const;

private:
    uint32_t user_frequency(const Candidate& candidate) const;
    CandidateScore score_with_user_frequency(
        const Candidate& candidate,
        uint32_t learned_frequency,
        const language::LanguageContext& context) const;

    RankingWeights weights_;
    // Non-owning. Injected dictionary and legacy model instances must outlive this ranker.
    const userdict::IUserDictionary* user_dictionary_ = nullptr;
    const language::ILanguageModel* language_model_ = nullptr;
    std::shared_ptr<const ILanguageModelFeatureProvider> language_model_feature_provider_;
    FeatureExtractor feature_extractor_;
    UnifiedRanker unified_ranker_;
};

} // namespace nian::input::ranker

#endif // NIAN_INPUT_RANKER_RANKER_H_
