#ifndef NIAN_INPUT_EXPRESSION_EXPRESSION_PROVIDER_H_
#define NIAN_INPUT_EXPRESSION_EXPRESSION_PROVIDER_H_

#include "input/expression/expression.h"
#include "input/expression/emotion_detector.h"
#include "input/expression/expression_ranker.h"

#include <string>
#include <vector>

namespace nian::input::expression {

class ExpressionProvider {
public:
    ExpressionProvider() = default;

    void SetEmotionDetector(const EmotionDetector& detector);
    void SetRanker(ExpressionRanker* ranker);

    void AddExpression(const std::string& trigger,
                       const std::string& expression,
                       double score,
                       const std::string& emotion,
                       ExpressionType type = ExpressionType::kSuffix);

    std::vector<ExpressionCandidate> GetCandidates(
        const std::string& text) const;

    std::vector<RankedExpression> GetRankedCandidates(
        const std::string& text) const;

    EmotionResult DetectEmotion(const std::string& text) const;

private:
    EmotionDetector detector_;
    ExpressionRanker* ranker_ = nullptr;
    std::vector<ExpressionEntry> entries_;
};

} // namespace nian::input::expression

#endif
