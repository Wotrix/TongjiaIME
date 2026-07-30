// nian-ime-core/src/input/ranker/feature_extractor.h
// Initial feature extraction and extension contracts for unified ranking.

#ifndef NIAN_INPUT_RANKER_FEATURE_EXTRACTOR_H_
#define NIAN_INPUT_RANKER_FEATURE_EXTRACTOR_H_

#include "input/language/language_model.h"
#include "input/ranker/candidate_score.h"
#include "input/ranker/ranking_feature.h"

#include <cstdint>
#include <string>
#include <vector>

namespace nian::input::expression {
struct EmotionResult;
struct ExpressionCandidate;
} // namespace nian::input::expression

namespace nian::input::ranker {

class ILanguageModelFeatureProvider {
public:
    virtual ~ILanguageModelFeatureProvider() = default;

    virtual double score(const language::LanguageContext& language_context,
                         const std::vector<std::string>& candidate_words) const = 0;
};

struct CandidateFeatureContext {
    const Candidate& candidate;
    const language::LanguageContext& language_context;
    uint32_t learned_frequency = 0;
};

struct ExpressionFeatureContext {
    const expression::ExpressionCandidate& candidate;
    const expression::EmotionResult& emotion;
    const std::string& original_text;
    double history_preference = 0.0;
};

class ICandidateFeatureProvider {
public:
    virtual ~ICandidateFeatureProvider() = default;

    virtual void append(const CandidateFeatureContext& context,
                        RankingFeature& feature) const = 0;
};

class IExpressionFeatureProvider {
public:
    virtual ~IExpressionFeatureProvider() = default;

    virtual void append(const ExpressionFeatureContext& context,
                        RankingFeature& feature) const = 0;
};

struct FeatureExtractionConfig {
    double position_path_share = 0.8;
    double position_segment_share = 0.2;
    double user_frequency_scale = 2.0;
    double max_user_frequency_bonus = 6.0;
    uint32_t min_user_frequency_for_bonus = 2;
    double brand_dictionary_bonus = 0.6;
    double place_dictionary_bonus = 0.5;
    double tech_dictionary_bonus = 0.4;
    double internet_dictionary_bonus = 0.7;
    double common_dictionary_bonus = 0.0;
};

// All provider pointers are non-owning. Callers must keep each provider alive
// for longer than the FeatureExtractor that references it.
class FeatureExtractor {
public:
    explicit FeatureExtractor(
        FeatureExtractionConfig config = {},
        const ILanguageModelFeatureProvider* language_model_provider = nullptr,
        std::vector<const ICandidateFeatureProvider*> candidate_providers = {},
        std::vector<const IExpressionFeatureProvider*> expression_providers = {});

    RankingFeature extract_candidate(const CandidateFeatureContext& context) const;
    RankingFeature extract_expression(const ExpressionFeatureContext& context) const;

private:
    FeatureExtractionConfig config_;
    const ILanguageModelFeatureProvider* language_model_provider_ = nullptr;
    std::vector<const ICandidateFeatureProvider*> candidate_providers_;
    std::vector<const IExpressionFeatureProvider*> expression_providers_;
};

} // namespace nian::input::ranker

#endif // NIAN_INPUT_RANKER_FEATURE_EXTRACTOR_H_