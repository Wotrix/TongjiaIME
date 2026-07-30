#ifndef NIAN_INPUT_EXPRESSION_EXPRESSION_RANKER_H_
#define NIAN_INPUT_EXPRESSION_EXPRESSION_RANKER_H_

#include "input/expression/expression.h"
#include "input/expression/emotion_detector.h"
#include "input/ranker/feature_extractor.h"
#include "input/ranker/unified_ranker.h"

#include <string>
#include <unordered_map>
#include <vector>

namespace nian::input::expression {

class ExpressionHistory {
public:
    void RecordSelection(const std::string& expression);
    double GetPreference(const std::string& expression) const;
private:
    std::unordered_map<std::string, int> selection_counts_;
};

class ExpressionRanker {
public:
    ExpressionRanker() = default;

    void SetHistory(ExpressionHistory* history);

    std::vector<RankedExpression> Rank(
        const std::vector<ExpressionCandidate>& candidates,
        const EmotionResult& emotion,
        const std::string& original_text) const;

private:
    ExpressionHistory* history_ = nullptr;
    ranker::FeatureExtractor feature_extractor_;
    ranker::UnifiedRanker unified_ranker_{{0.0, 2.0, 0.0, 0.0, 1.0, 0.0}};
};

} // namespace nian::input::expression

#endif
