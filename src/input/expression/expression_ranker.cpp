#include "input/expression/expression_ranker.h"

#include <algorithm>
#include <cmath>
#include <utility>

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
    const std::string& original_text) const {

    std::vector<RankedExpression> ranked;

    for (const auto& candidate : candidates) {
        const double history_preference = history_ == nullptr
            ? 0.0 : history_->GetPreference(candidate.expression);
        const ranker::RankingFeature feature = feature_extractor_.extract_expression(
            {candidate, emotion, original_text, history_preference});
        RankedExpression output;
        output.text = candidate.text;
        output.expression = candidate.expression;
        output.emotion = candidate.emotion;
        output.type = candidate.type;
        output.user_preference = history_preference;
        output.intensity = emotion.intensity;
        output.score = unified_ranker_.score(feature);
        ranked.push_back(std::move(output));
    }

    std::stable_sort(ranked.begin(), ranked.end(),
        [](const RankedExpression& lhs, const RankedExpression& rhs) {
            return lhs.score > rhs.score;
        });

    return ranked;
}

} // namespace nian::input::expression
