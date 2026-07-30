// nian-ime-core/src/input/ranker/ranker.cpp
// CandidateRanker compatibility facade over the unified ranking layer.

#include "input/ranker/ranker.h"
#include "input/language/language_model.h"
#include "input/userdict/user_dictionary.h"

#include <algorithm>
#include <cmath>
#include <limits>
#include <memory>
#include <utility>

namespace nian::input::ranker {
namespace {

const double kLegacyFrequencyFeatureScale = std::log1p(
    static_cast<double>(std::numeric_limits<uint32_t>::max()));
const double kLegacyPositionPathFeatureScale =
    std::log1p(kLegacyFrequencyFeatureScale);

// Re-expand legacy weights into the units expected before FeatureExtractor
// normalizes dictionary and decoder-path signals. The final weighted sum remains
// exclusively in UnifiedRanker.
double ScaleLegacyWeight(double weight, double feature_scale) {
    const double sanitized_legacy_value = ClampNonnegativeWeight(weight);
    if (sanitized_legacy_value == 0.0 || feature_scale <= 0.0) {
        return 0.0;
    }
    return std::min(sanitized_legacy_value,
                    std::numeric_limits<double>::max() / feature_scale) *
        feature_scale;
}

double LegacyPositionPathWeight(const RankingWeights& weights) {
    return ScaleLegacyWeight(weights.path, kLegacyPositionPathFeatureScale);
}

double LegacyPositionSegmentWeight(const RankingWeights& weights) {
    return ClampNonnegativeWeight(weights.length);
}

RankingConfig ToRankingConfig(const RankingWeights& weights) {
    const double path_weight = LegacyPositionPathWeight(weights);
    const double segment_weight = LegacyPositionSegmentWeight(weights);
    return {ScaleLegacyWeight(weights.frequency, kLegacyFrequencyFeatureScale),
            ClampNonnegativeWeight(weights.max_user_frequency_bonus),
            path_weight + segment_weight,
            ClampNonnegativeWeight(weights.language),
            0.0,
            ClampNonnegativeWeight(weights.context_weight)};
}

FeatureExtractionConfig ToFeatureExtractionConfig(const RankingWeights& weights) {
    const double path_weight = LegacyPositionPathWeight(weights);
    const double segment_weight = LegacyPositionSegmentWeight(weights);
    const double total = path_weight + segment_weight;
    return {total > 0.0 ? path_weight / total : 0.0,
            total > 0.0 ? segment_weight / total : 0.0,
            ClampNonnegativeWeight(weights.user_frequency),
            ClampNonnegativeWeight(weights.max_user_frequency_bonus),
            weights.min_user_frequency_for_bonus,
            ClampNonnegativeWeight(weights.brand_weight),
            ClampNonnegativeWeight(weights.place_weight),
            ClampNonnegativeWeight(weights.tech_weight),
            ClampNonnegativeWeight(weights.internet_weight),
            ClampNonnegativeWeight(weights.common_weight)};
}

class LegacyLanguageModelFeatureProvider final : public ILanguageModelFeatureProvider {
public:
    explicit LegacyLanguageModelFeatureProvider(const language::ILanguageModel* model)
        : model_(model) {}

    double score(const language::LanguageContext& context,
                 const std::vector<std::string>& candidate_words) const override {
        if (model_ == nullptr) {
            return 0.0;
        }

        std::vector<std::string> words = context.preceding_words;
        words.insert(words.end(), candidate_words.begin(), candidate_words.end());
        const double log_probability = model_->score(words);
        return std::isfinite(log_probability) && log_probability <= 0.0
            ? ClampUnitScore(std::exp(log_probability))
            : 0.0;
    }

private:
    const language::ILanguageModel* model_ = nullptr;
};

std::shared_ptr<const ILanguageModelFeatureProvider> MakeLegacyLanguageModelFeatureProvider(
    const language::ILanguageModel* language_model) {
    if (language_model == nullptr) {
        return nullptr;
    }
    return std::make_shared<LegacyLanguageModelFeatureProvider>(language_model);
}

} // namespace

CandidateRanker::CandidateRanker(RankingWeights weights)
    : weights_(weights),
      language_model_feature_provider_(nullptr),
      feature_extractor_(ToFeatureExtractionConfig(weights_),
                         language_model_feature_provider_.get()),
      unified_ranker_(ToRankingConfig(weights_)) {}

CandidateRanker::CandidateRanker(
    const userdict::IUserDictionary* user_dictionary,
    RankingWeights weights)
    : weights_(weights),
      user_dictionary_(user_dictionary),
      language_model_feature_provider_(nullptr),
      feature_extractor_(ToFeatureExtractionConfig(weights_),
                         language_model_feature_provider_.get()),
      unified_ranker_(ToRankingConfig(weights_)) {}

CandidateRanker::CandidateRanker(
    const language::ILanguageModel* language_model,
    RankingWeights weights)
    : weights_(weights),
      language_model_(language_model),
      language_model_feature_provider_(
          MakeLegacyLanguageModelFeatureProvider(language_model_)),
      feature_extractor_(ToFeatureExtractionConfig(weights_),
                         language_model_feature_provider_.get()),
      unified_ranker_(ToRankingConfig(weights_)) {}

CandidateRanker::CandidateRanker(
    const userdict::IUserDictionary* user_dictionary,
    const language::ILanguageModel* language_model,
    RankingWeights weights)
    : weights_(weights),
      user_dictionary_(user_dictionary),
      language_model_(language_model),
      language_model_feature_provider_(
          MakeLegacyLanguageModelFeatureProvider(language_model_)),
      feature_extractor_(ToFeatureExtractionConfig(weights_),
                         language_model_feature_provider_.get()),
      unified_ranker_(ToRankingConfig(weights_)) {}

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
    const RankingFeature feature = feature_extractor_.extract_candidate(
        {candidate, context, learned_frequency});
    return {feature.dictionary_score,
            feature.position_score,
            0.0,
            feature.user_score,
            feature.language_model_score,
            0.0,
            feature.context_score,
            unified_ranker_.score(feature)};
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
