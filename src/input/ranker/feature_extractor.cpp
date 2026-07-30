// nian-ime-core/src/input/ranker/feature_extractor.cpp
// Initial feature extraction for unified ranking.

#include "input/ranker/feature_extractor.h"

#include "input/expression/emotion_detector.h"
#include "input/expression/expression.h"

#include <algorithm>
#include <cmath>
#include <limits>
#include <utility>

namespace nian::input::ranker {
namespace {

const double kMaxFrequencyLog = std::log1p(
    static_cast<double>(std::numeric_limits<uint32_t>::max()));

[[nodiscard]] double DictionaryTagBonus(const Candidate& candidate,
                                        const FeatureExtractionConfig& config) {
    if (candidate.tag == "brand") {
        return ClampNonnegativeWeight(config.brand_dictionary_bonus);
    }
    if (candidate.tag == "place") {
        return ClampNonnegativeWeight(config.place_dictionary_bonus);
    }
    if (candidate.tag == "tech") {
        return ClampNonnegativeWeight(config.tech_dictionary_bonus);
    }
    if (candidate.tag == "internet") {
        return ClampNonnegativeWeight(config.internet_dictionary_bonus);
    }
    if (candidate.tag == "common") {
        return ClampNonnegativeWeight(config.common_dictionary_bonus);
    }
    return 0.0;
}

[[nodiscard]] double LargestDictionaryTagBonus(const FeatureExtractionConfig& config) {
    return std::max({ClampNonnegativeWeight(config.brand_dictionary_bonus),
                     ClampNonnegativeWeight(config.place_dictionary_bonus),
                     ClampNonnegativeWeight(config.tech_dictionary_bonus),
                     ClampNonnegativeWeight(config.internet_dictionary_bonus),
                     ClampNonnegativeWeight(config.common_dictionary_bonus)});
}

} // namespace

FeatureExtractor::FeatureExtractor(
    FeatureExtractionConfig config,
    const ILanguageModelFeatureProvider* language_model_provider,
    std::vector<const ICandidateFeatureProvider*> candidate_providers,
    std::vector<const IExpressionFeatureProvider*> expression_providers)
    : config_(std::move(config)),
      language_model_provider_(language_model_provider),
      candidate_providers_(std::move(candidate_providers)),
      expression_providers_(std::move(expression_providers)) {}

RankingFeature FeatureExtractor::extract_candidate(const CandidateFeatureContext& context) const {
    RankingFeature feature;

    const size_t segments = std::max<size_t>(1, context.candidate.segment_count);
    const double frequency = std::log1p(static_cast<double>(context.candidate.frequency)) /
        kMaxFrequencyLog;
    const double path = std::log1p(std::max(0.0, context.candidate.path_score) /
        static_cast<double>(segments)) / std::log1p(kMaxFrequencyLog);
    const double segment = 1.0 / static_cast<double>(segments);
    feature.position_score = ClampUnitScore(config_.position_path_share * path +
        config_.position_segment_share * segment);

    const double cap = ClampNonnegativeWeight(config_.max_user_frequency_bonus);
    if (context.learned_frequency >= config_.min_user_frequency_for_bonus && cap > 0.0) {
        const double bonus = std::min(cap,
            ClampNonnegativeWeight(config_.user_frequency_scale) *
                std::log1p(static_cast<double>(context.learned_frequency)));
        feature.user_score = ClampUnitScore(bonus / cap);
    }

    const double maximum_tag_bonus = LargestDictionaryTagBonus(config_);
    const double normalized_tag_bonus = maximum_tag_bonus > 0.0
        ? DictionaryTagBonus(context.candidate, config_) / maximum_tag_bonus
        : 0.0;
    feature.dictionary_score = ClampUnitScore(
        frequency + (1.0 - frequency) * normalized_tag_bonus);

    std::vector<std::string> candidate_words = context.candidate.words;
    if (candidate_words.empty()) {
        candidate_words = {context.candidate.word};
    }
    if (language_model_provider_ != nullptr) {
        feature.language_model_score = ClampUnitScore(
            language_model_provider_->score(context.language_context, candidate_words));
    }

    feature.context_score = 0.0;
    for (const ICandidateFeatureProvider* provider : candidate_providers_) {
        if (provider != nullptr) {
            provider->append(context, feature);
        }
    }

    return SanitizeRankingFeature(feature);
}

RankingFeature FeatureExtractor::extract_expression(const ExpressionFeatureContext& context) const {
    RankingFeature feature;
    feature.dictionary_score = 0.0;
    feature.position_score = 0.0;
    feature.language_model_score = 0.0;
    feature.context_score = 0.0;
    feature.expression_score = ClampUnitScore(context.candidate.score * context.emotion.intensity);
    feature.user_score = ClampUnitScore(context.history_preference / 2.0);

    for (const IExpressionFeatureProvider* provider : expression_providers_) {
        if (provider != nullptr) {
            provider->append(context, feature);
        }
    }

    return SanitizeRankingFeature(feature);
}

} // namespace nian::input::ranker