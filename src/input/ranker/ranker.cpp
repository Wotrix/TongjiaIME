// nian-ime-core/src/input/ranker/ranker.cpp
// Candidate Ranking v0 implementation

#include "input/ranker/ranker.h"
#include "input/userdict/user_dictionary.h"

#include <algorithm>
#include <cmath>

namespace nian::input::ranker {
namespace {

double nonnegative_finite(double value) {
    return std::isfinite(value) && value > 0.0 ? value : 0.0;
}

} // namespace

CandidateRanker::CandidateRanker(RankingWeights weights) : weights_(weights) {}

CandidateRanker::CandidateRanker(
    const userdict::IUserDictionary* user_dictionary,
    RankingWeights weights)
    : weights_(weights), user_dictionary_(user_dictionary) {}

uint32_t CandidateRanker::user_frequency(const Candidate& candidate) const {
    if (user_dictionary_ == nullptr) {
        return 0;
    }
    return user_dictionary_->get_frequency(candidate.word);
}

CandidateScore CandidateRanker::score_with_user_frequency(
    const Candidate& candidate,
    uint32_t learned_frequency) const {
    const size_t segment_count = std::max<size_t>(1, candidate.segment_count);
    const double normalized_segments = static_cast<double>(segment_count);

    CandidateScore result;
    result.frequency_score =
        weights_.frequency * std::log1p(static_cast<double>(candidate.frequency));
    result.path_score = weights_.path * candidate.path_score / normalized_segments;
    result.length_bonus = weights_.length / normalized_segments;
    if (learned_frequency >= weights_.min_user_frequency_for_bonus) {
        const double user_weight = nonnegative_finite(weights_.user_frequency);
        const double max_bonus =
            nonnegative_finite(weights_.max_user_frequency_bonus);
        result.user_frequency_bonus = std::min(
            max_bonus,
            user_weight * std::log1p(static_cast<double>(learned_frequency)));
    }
    return result;
}

CandidateScore CandidateRanker::score(const Candidate& candidate) const {
    return score_with_user_frequency(candidate, user_frequency(candidate));
}

std::vector<Candidate> CandidateRanker::rank(
    const std::vector<Candidate>& candidates) const {
    std::vector<Candidate> ranked = candidates;

    for (auto& candidate : ranked) {
        candidate.user_frequency = user_frequency(candidate);
        candidate.score =
            score_with_user_frequency(candidate, candidate.user_frequency).total();
    }

    std::stable_sort(ranked.begin(), ranked.end(),
        [](const Candidate& lhs, const Candidate& rhs) {
            return lhs.score > rhs.score;
        });

    return ranked;
}

} // namespace nian::input::ranker
