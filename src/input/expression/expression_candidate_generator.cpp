#include "input/expression/expression_candidate_generator.h"

#include "input/ranker/ranking_feature.h"

#include <unordered_set>
#include <utility>
#include <vector>

namespace nian::input::expression {

std::vector<ExpressionCandidate> ExpressionCandidateGenerator::Generate(
    const std::string& text,
    const ExpressionContext& context,
    const std::vector<KnowledgeExpression>& entries) const {
    std::vector<ExpressionCandidate> candidates;
    std::unordered_set<std::string> seen_values;

    for (const KnowledgeExpression& entry : entries) {
        if (!seen_values.insert(entry.value).second) {
            continue;
        }

        ExpressionCandidate candidate;
        candidate.expression = entry.value;
        candidate.emotion = context.emotion;
        candidate.score = ranker::ClampUnitScore(entry.base_score);
        if (entry.type == "emoji") {
            candidate.type = ExpressionType::kAppend;
            candidate.text = text + " " + entry.value;
        } else if (entry.type == "kaomoji") {
            candidate.type = ExpressionType::kSuffix;
            candidate.text = text + "(" + entry.value + ")";
        } else {
            continue;
        }
        candidates.push_back(std::move(candidate));
    }

    return candidates;
}

} // namespace nian::input::expression
