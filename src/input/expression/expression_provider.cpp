#include "input/expression/expression_provider.h"

#include <algorithm>

namespace nian::input::expression {

void ExpressionProvider::SetEmotionDetector(const EmotionDetector& detector) {
    detector_ = detector;
}

void ExpressionProvider::SetRanker(ExpressionRanker* ranker) {
    ranker_ = ranker;
}

void ExpressionProvider::AddExpression(
    const std::string& trigger,
    const std::string& expression,
    double score,
    const std::string& emotion,
    ExpressionType type) {
    entries_.push_back({trigger, expression, score, emotion, type});
}

EmotionResult ExpressionProvider::DetectEmotion(
    const std::string& text) const {
    return detector_.Detect(text);
}

std::vector<ExpressionCandidate> ExpressionProvider::GetCandidates(
    const std::string& text) const {

    std::vector<ExpressionCandidate> results;
    EmotionResult emotion_result = detector_.Detect(text);
    if (emotion_result.confidence < 0.5) {
        return results;
    }

    for (const auto& entry : entries_) {
        bool trigger_match = text.find(entry.trigger) != std::string::npos;
        bool emotion_match = entry.emotion == emotion_result.emotion;

        if (trigger_match || emotion_match) {
            ExpressionCandidate candidate;
            candidate.expression = entry.expression;
            candidate.emotion = entry.emotion;
            candidate.type = entry.type;

            switch (entry.type) {
                case ExpressionType::kAppend:
                    candidate.text = text + " " + entry.expression;
                    break;
                case ExpressionType::kSuffix:
                    candidate.text = text + "(" + entry.expression + ")";
                    break;
                case ExpressionType::kReplace:
                    candidate.text = entry.expression;
                    break;
                case ExpressionType::kPrefix:
                    candidate.text = entry.expression + " " + text;
                    break;
            }

            double match_score = entry.score * emotion_result.confidence;
            if (trigger_match && emotion_match) {
                match_score *= 1.5;
            }
            candidate.score = match_score;

            results.push_back(candidate);
        }
    }

    std::sort(results.begin(), results.end(),
              [](const ExpressionCandidate& a, const ExpressionCandidate& b) {
                  return a.score > b.score;
              });

    if (results.size() > 5) {
        results.resize(5);
    }

    return results;
}

std::vector<RankedExpression> ExpressionProvider::GetRankedCandidates(
    const std::string& text) const {

    auto candidates = GetCandidates(text);
    if (candidates.empty() || ranker_ == nullptr) {
        std::vector<RankedExpression> fallback;
        for (const auto& c : candidates) {
            RankedExpression re;
            re.text = c.text;
            re.expression = c.expression;
            re.emotion = c.emotion;
            re.score = c.score;
            re.type = c.type;
            fallback.push_back(re);
        }
        return fallback;
    }

    EmotionResult emotion = detector_.Detect(text);
    return ranker_->Rank(candidates, emotion, text);
}

} // namespace nian::input::expression
