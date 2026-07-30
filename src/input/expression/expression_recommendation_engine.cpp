#include "input/expression/expression_recommendation_engine.h"

#include <filesystem>
#include <string>
#include <utility>
#include <vector>

namespace nian::input::expression {
namespace {

void SetError(std::string* error, const std::string& message) {
    if (error != nullptr) {
        *error = message;
    }
}

bool LoadScenarioDetector(const std::filesystem::path& path,
                          ScenarioDetector* detector,
                          std::string* error) {
    std::string load_error;
    if (detector->LoadFromJsonFile(path.string(), &load_error)) {
        return true;
    }
    SetError(error, "scenario.json: " + load_error);
    return false;
}

bool LoadContextAnalyzer(const std::filesystem::path& path,
                         ExpressionContextAnalyzer* analyzer,
                         std::string* error) {
    std::string load_error;
    if (analyzer->LoadEmotionRulesFromJsonFile(path.string(), &load_error)) {
        return true;
    }
    SetError(error, "emotion.json: " + load_error);
    return false;
}

bool LoadKnowledgeBase(const std::filesystem::path& path,
                       ExpressionKnowledgeBase* knowledge_base,
                       std::string* error) {
    std::string load_error;
    if (knowledge_base->LoadFromJsonFile(path.string(), &load_error)) {
        return true;
    }
    SetError(error, "expression_map.json: " + load_error);
    return false;
}

} // namespace

bool ExpressionRecommendationEngine::LoadDataDirectory(const std::string& directory,
                                                        std::string* error) {
    const std::filesystem::path data_directory(directory);
    ScenarioDetector loaded_scenario_detector;
    ExpressionContextAnalyzer loaded_context_analyzer;
    ExpressionKnowledgeBase loaded_knowledge_base;

    if (!LoadScenarioDetector(data_directory / "scenario.json",
                              &loaded_scenario_detector, error)) {
        return false;
    }

    loaded_context_analyzer.SetScenarioDetector(&loaded_scenario_detector);
    if (!LoadContextAnalyzer(data_directory / "emotion.json",
                             &loaded_context_analyzer, error)) {
        return false;
    }

    if (!LoadKnowledgeBase(data_directory / "expression_map.json",
                           &loaded_knowledge_base, error)) {
        return false;
    }

    scenario_detector_ = std::move(loaded_scenario_detector);
    context_analyzer_ = std::move(loaded_context_analyzer);
    context_analyzer_.SetScenarioDetector(&scenario_detector_);
    knowledge_base_ = std::move(loaded_knowledge_base);
    if (error != nullptr) {
        error->clear();
    }
    return true;
}

void ExpressionRecommendationEngine::SetRanker(ExpressionRanker* ranker) {
    ranker_ = ranker;
}

std::vector<RankedExpression> ExpressionRecommendationEngine::Recommend(
    const std::string& text) const {
    if (text.empty() || ranker_ == nullptr) {
        return {};
    }

    const ExpressionContext context = context_analyzer_.Analyze(text);
    if (context.emotion.empty() || context.scenario.empty() || context.intensity <= 0.0) {
        return {};
    }

    const auto entries = knowledge_base_.Find(context);
    const auto candidates = candidate_generator_.Generate(text, context, entries);
    if (candidates.empty()) {
        return {};
    }

    EmotionResult ranker_emotion;
    ranker_emotion.emotion = context.emotion;
    ranker_emotion.confidence = 1.0;
    ranker_emotion.intensity = context.intensity;
    return ranker_->Rank(candidates, ranker_emotion, text);
}

} // namespace nian::input::expression