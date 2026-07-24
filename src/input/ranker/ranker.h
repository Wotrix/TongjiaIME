// nian-ime-core/src/input/ranker/ranker.h
// Post-decoder candidate ranking interface

#ifndef NIAN_INPUT_RANKER_RANKER_H_
#define NIAN_INPUT_RANKER_RANKER_H_

#include "input/ranker/candidate_score.h"

#include <vector>

namespace nian::input::userdict {
class IUserDictionary;
}

namespace nian::input::ranker {

class CandidateRanker {
public:
    explicit CandidateRanker(RankingWeights weights = {});
    CandidateRanker(const userdict::IUserDictionary* user_dictionary,
                    RankingWeights weights = {});

    // Scores and stably sorts a copy of decoder candidates.
    std::vector<Candidate> rank(const std::vector<Candidate>& candidates) const;

    // Exposed for diagnostics and future composition with additional models.
    CandidateScore score(const Candidate& candidate) const;

private:
    uint32_t user_frequency(const Candidate& candidate) const;
    CandidateScore score_with_user_frequency(
        const Candidate& candidate,
        uint32_t learned_frequency) const;

    RankingWeights weights_;
    // Non-owning. The injected dictionary must outlive this ranker.
    const userdict::IUserDictionary* user_dictionary_ = nullptr;
};

} // namespace nian::input::ranker

#endif // NIAN_INPUT_RANKER_RANKER_H_
