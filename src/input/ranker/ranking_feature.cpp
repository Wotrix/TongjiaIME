// nian-ime-core/src/input/ranker/ranking_feature.cpp
// Feature and configuration sanitization for the unified ranking layer.

#include "input/ranker/ranking_feature.h"

#include <cmath>

namespace nian::input::ranker {

double ClampUnitScore(double score) {
    if (!std::isfinite(score) || score <= 0.0) {
        return 0.0;
    }
    return score > 1.0 ? 1.0 : score;
}

double ClampNonnegativeWeight(double weight) {
    if (!std::isfinite(weight) || weight <= 0.0) {
        return 0.0;
    }
    return weight;
}

RankingFeature SanitizeRankingFeature(const RankingFeature& feature) {
    return {
        ClampUnitScore(feature.dictionary_score),
        ClampUnitScore(feature.user_score),
        ClampUnitScore(feature.position_score),
        ClampUnitScore(feature.language_model_score),
        ClampUnitScore(feature.expression_score),
        ClampUnitScore(feature.context_score),
    };
}

RankingConfig SanitizeRankingConfig(const RankingConfig& config) {
    return {
        ClampNonnegativeWeight(config.dictionary_weight),
        ClampNonnegativeWeight(config.user_weight),
        ClampNonnegativeWeight(config.position_weight),
        ClampNonnegativeWeight(config.language_model_weight),
        ClampNonnegativeWeight(config.expression_weight),
        ClampNonnegativeWeight(config.context_weight),
    };
}

} // namespace nian::input::ranker
