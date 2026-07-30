#ifndef NIAN_INPUT_EXPRESSION_EXPRESSION_RECOMMENDATION_ENGINE_H_
#define NIAN_INPUT_EXPRESSION_EXPRESSION_RECOMMENDATION_ENGINE_H_

#include "input/expression/expression_candidate_generator.h"
#include "input/expression/expression_context_analyzer.h"
#include "input/expression/expression_knowledge_base.h"
#include "input/expression/expression_ranker.h"
#include "input/expression/scenario_detector.h"

#include <string>
#include <vector>

namespace nian::input::expression {

class ExpressionRecommendationEngine {
public:
    ExpressionRecommendationEngine() = default;
    ExpressionRecommendationEngine(const ExpressionRecommendationEngine&) = delete;
    ExpressionRecommendationEngine& operator=(const ExpressionRecommendationEngine&) = delete;
    ExpressionRecommendationEngine(ExpressionRecommendationEngine&&) = delete;
    ExpressionRecommendationEngine& operator=(ExpressionRecommendationEngine&&) = delete;
    bool LoadDataDirectory(const std::string& directory,
                           std::string* error = nullptr);
    void SetRanker(ExpressionRanker* ranker);
    std::vector<RankedExpression> Recommend(const std::string& text) const;

private:
    ScenarioDetector scenario_detector_;
    ExpressionContextAnalyzer context_analyzer_;
    ExpressionKnowledgeBase knowledge_base_;
    ExpressionCandidateGenerator candidate_generator_;
    ExpressionRanker* ranker_ = nullptr;
};

} // namespace nian::input::expression

#endif