#include "input/expression/expression_ranker.h"

#include <algorithm>
#include <cmath>

namespace nian::input::expression {

void ExpressionHistory::RecordSelection(const std::string& expression) {
    selection_counts_[expression]++;
}

double ExpressionHistory::GetPreference(const std::string& expression) const {
    auto it = selection_counts_.find(expression);
    if (it != selection_counts_.end()) {
        return std::min(static_cast<double>(it->second) * 0.15, 2.0);
    }
    return 0.0;
}

void ExpressionRanker::SetHistory(ExpressionHistory* history) {
    history_ = history;
}

std::vector<RankedExpression> ExpressionRanker::Rank(
    const std::vector<ExpressionCandidate>& candidates,
    const EmotionResult& emotion,
    const std::string& /*original_text*/) const {

    std::vector<RankedExpression> ranked;

    for (const auto& candidate : candidates) {
        RankedExpression re;
        re.text = candidate.text;
        re.expression = candidate.expression;
        re.emotion = candidate.emotion;
        re.type = candidate.type;

        double score = candidate.score;

        score *= emotion.intensity;

        if (history_ != nullptr) {
            re.user_preference = history_->GetPreference(candidate.expression);
            score += re.user_preference;
        }

        re.score = score;
        re.intensity = emotion.intensity;
        ranked.push_back(re);
    }

    std::sort(ranked.begin(), ranked.end(),
              [](const RankedExpression& a, const RankedExpression& b) {
                  return a.score > b.score;
              });

    return ranked;
}

} // namespace nian::input::expression
