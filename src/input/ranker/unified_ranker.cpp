// nian-ime-core/src/input/ranker/unified_ranker.cpp
// The sole final-score implementation for the unified ranking layer.

#include "input/ranker/unified_ranker.h"

namespace nian::input::ranker {

UnifiedRanker::UnifiedRanker(RankingConfig config)
    : config_(SanitizeRankingConfig(config)) {}

double UnifiedRanker::score(const RankingFeature& feature) const {
    const RankingFeature sanitized_feature = SanitizeRankingFeature(feature);
    return sanitized_feature.dictionary_score * config_.dictionary_weight +
           sanitized_feature.user_score * config_.user_weight +
           sanitized_feature.position_score * config_.position_weight +
           sanitized_feature.language_model_score * config_.language_model_weight +
           sanitized_feature.expression_score * config_.expression_weight +
           sanitized_feature.context_score * config_.context_weight;
}

const RankingConfig& UnifiedRanker::config() const {
    return config_;
}

} // namespace nian::input::ranker
