// nian-ime-core/src/input/ranker/ranking_feature.h
// Sanitized feature model for the unified ranking layer.

#ifndef NIAN_INPUT_RANKER_RANKING_FEATURE_H_
#define NIAN_INPUT_RANKER_RANKING_FEATURE_H_

namespace nian::input::ranker {

struct RankingFeature {
    double dictionary_score = 0.0;
    double user_score = 0.0;
    double position_score = 0.0;
    double language_model_score = 0.0;
    double expression_score = 0.0;
    double context_score = 0.0;
};

struct RankingConfig {
    double dictionary_weight = 1.0;
    double user_weight = 1.0;
    double position_weight = 1.0;
    double language_model_weight = 1.0;
    double expression_weight = 1.0;
    double context_weight = 1.0;
};

double ClampUnitScore(double score);
double ClampNonnegativeWeight(double weight);
RankingFeature SanitizeRankingFeature(const RankingFeature& feature);
RankingConfig SanitizeRankingConfig(const RankingConfig& config);

} // namespace nian::input::ranker

#endif // NIAN_INPUT_RANKER_RANKING_FEATURE_H_
