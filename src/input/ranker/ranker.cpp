// nian-ime-core/src/input/ranker/ranker.cpp
// Candidate Ranking v0 implementation

#include "input/ranker/ranker.h"
#include "input/language/language_model.h"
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

CandidateRanker::CandidateRanker(
    const language::ILanguageModel* language_model,
    RankingWeights weights)
    : weights_(weights), language_model_(language_model) {}

CandidateRanker::CandidateRanker(
    const userdict::IUserDictionary* user_dictionary,
    const language::ILanguageModel* language_model,
    RankingWeights weights)
    : weights_(weights), user_dictionary_(user_dictionary), language_model_(language_model) {}

uint32_t CandidateRanker::user_frequency(const Candidate& candidate) const {
    if (user_dictionary_ == nullptr) {
        return 0;
    }
    return user_dictionary_->get_frequency(candidate.word);
}

CandidateScore CandidateRanker::score_with_user_frequency(
    const Candidate& candidate,
    uint32_t learned_frequency,
    const language::LanguageContext& context) const {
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
    if (language_model_ != nullptr && std::isfinite(weights_.language)) {
        std::vector<std::string> words = context.preceding_words;
        if (candidate.words.empty()) {
            words.push_back(candidate.word);
        } else {
            words.insert(words.end(), candidate.words.begin(), candidate.words.end());
        }
        const double language_score = language_model_->score(words);
        if (std::isfinite(language_score)) {
            result.language_model_score = weights_.language * language_score;
        }
    }
    // Context scoring: boost candidates that fit preceding words
    if (language_model_ != nullptr && std::isfinite(weights_.context_weight) &&
        weights_.context_weight > 0.0 && !context.preceding_words.empty()) {
        std::vector<std::string> ctx_words = context.preceding_words;
        // Append only the last context word + candidate for tighter context score
        if (ctx_words.size() > 1) {
            ctx_words = {ctx_words[ctx_words.size() - 1]};
        }
        if (candidate.words.empty()) {
            ctx_words.push_back(candidate.word);
        } else {
            ctx_words.push_back(candidate.words[0]);
        }
        const double ctx_score = language_model_->score(ctx_words);
        if (std::isfinite(ctx_score)) {
            // Context score is positive bonus - higher for better fits
            result.context_score = weights_.context_weight * (ctx_score + 10.0);
        }
    }
    // Category score based on tag
    double cat_boost = 0.0;
    if (candidate.tag == "brand") cat_boost = weights_.brand_weight;
    else if (candidate.tag == "place") cat_boost = weights_.place_weight;
    else if (candidate.tag == "tech") cat_boost = weights_.tech_weight;
    else if (candidate.tag == "internet") cat_boost = weights_.internet_weight;
    else if (candidate.tag == "common") cat_boost = weights_.common_weight;
    if (cat_boost > 0.0) {
        result.category_score = cat_boost * std::log1p(static_cast<double>(candidate.frequency));
    }
    return result;
}

CandidateScore CandidateRanker::score(const Candidate& candidate) const {
    return score(candidate, language::LanguageContext{});
}

CandidateScore CandidateRanker::score(
    const Candidate& candidate,
    const language::LanguageContext& context) const {
    return score_with_user_frequency(candidate, user_frequency(candidate), context);
}

std::vector<Candidate> CandidateRanker::rank(
    const std::vector<Candidate>& candidates) const {
    return rank(candidates, language::LanguageContext{});
}

std::vector<Candidate> CandidateRanker::rank(
    const std::vector<Candidate>& candidates,
    const language::LanguageContext& context) const {
    std::vector<Candidate> ranked = candidates;

    for (auto& candidate : ranked) {
        candidate.user_frequency = user_frequency(candidate);
        const CandidateScore breakdown =
            score_with_user_frequency(candidate, candidate.user_frequency, context);
        candidate.language_score = breakdown.language_model_score;
        candidate.score = breakdown.total();
    }

    std::stable_sort(ranked.begin(), ranked.end(),
        [](const Candidate& lhs, const Candidate& rhs) {
            return lhs.score > rhs.score;
        });
    return ranked;
}

} // namespace nian::input::ranker
