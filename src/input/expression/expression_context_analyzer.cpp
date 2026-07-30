#include "input/expression/expression_context_analyzer.h"

#include "input/expression/expression_json.h"
#include "input/expression/scenario_detector.h"

#include <algorithm>
#include <fstream>
#include <iterator>
#include <string>
#include <utility>
#include <vector>

namespace nian::input::expression {
namespace {

using json::Value;

void SetError(std::string* error, const std::string& message) {
    if (error != nullptr) {
        *error = message;
    }
}

bool ReadFile(const std::string& path, std::string* contents, std::string* error) {
    std::ifstream input(path, std::ios::binary);
    if (!input) {
        SetError(error, "unable to open emotion rules: " + path);
        return false;
    }

    *contents = std::string(std::istreambuf_iterator<char>(input),
                            std::istreambuf_iterator<char>());
    if (!input.good() && !input.eof()) {
        SetError(error, "unable to read emotion rules: " + path);
        return false;
    }
    return true;
}

bool AddEmotionRuleStrings(const Value* value,
                           const std::string& field,
                           const std::string& emotion,
                           bool compound,
                           EmotionDetector* detector,
                           std::string* error) {
    if (value == nullptr || !value->is_array()) {
        SetError(error, field + " must be an array of strings");
        return false;
    }

    for (const Value& entry : value->as_array()) {
        if (!entry.is_string() || entry.as_string().empty()) {
            SetError(error, field + " must contain non-empty strings");
            return false;
        }
        if (compound) {
            detector->AddCompoundPattern(emotion, entry.as_string());
        } else {
            detector->AddEmotionKeyword(emotion, entry.as_string());
        }
    }
    return true;
}

std::string NormalizeEmotion(const std::string& emotion) {
    if (emotion == "positive" || emotion == "success" ||
        emotion == "encourage") {
        return "joy";
    }
    if (emotion == "sad") {
        return "sadness";
    }
    if (emotion == "angry") {
        return "anger";
    }
    if (emotion == "shocked") {
        return "surprise";
    }
    if (emotion == "sleep" || emotion == "tired") {
        return "tired";
    }
    if (emotion == "shy") {
        return "embarrassed";
    }
    return emotion;
}

void AppendDistinct(std::vector<std::string>* keywords, const std::string& value) {
    if (!value.empty() &&
        std::find(keywords->begin(), keywords->end(), value) == keywords->end()) {
        keywords->push_back(value);
    }
}

} // namespace

bool ExpressionContextAnalyzer::LoadEmotionRulesFromJsonFile(
    const std::string& path,
    std::string* error) {
    std::string contents;
    if (!ReadFile(path, &contents, error)) {
        return false;
    }

    Value root;
    std::string parse_error;
    if (!json::Parse(contents, &root, &parse_error)) {
        SetError(error, "invalid emotion JSON: " + parse_error);
        return false;
    }
    if (!root.is_object()) {
        SetError(error, "emotion JSON root must be an object");
        return false;
    }

    EmotionDetector parsed_detector;
    for (const auto& emotion_entry : root.as_object()) {
        const std::string& emotion = emotion_entry.first;
        const Value& rules = emotion_entry.second;
        if (emotion.empty() || !rules.is_object()) {
            SetError(error, "each emotion rule must be a named object");
            return false;
        }
        if (!AddEmotionRuleStrings(rules.Find("keywords"), "keywords", emotion,
                                   false, &parsed_detector, error) ||
            !AddEmotionRuleStrings(rules.Find("compounds"), "compounds", emotion,
                                   true, &parsed_detector, error)) {
            return false;
        }
    }

    emotion_detector_ = std::move(parsed_detector);
    if (error != nullptr) {
        error->clear();
    }
    return true;
}

void ExpressionContextAnalyzer::SetScenarioDetector(
    const ScenarioDetector* detector) {
    scenario_detector_ = detector;
}

ExpressionContext ExpressionContextAnalyzer::Analyze(const std::string& text) const {
    ExpressionContext context;
    const EmotionResult emotion_result = emotion_detector_.Detect(text);
    if (!emotion_result.emotion.empty()) {
        context.emotion = NormalizeEmotion(emotion_result.emotion);
        context.intensity = emotion_result.intensity;
    }

    if (scenario_detector_ == nullptr) {
        if (!emotion_result.matched_keyword.empty()) {
            AppendDistinct(&context.keywords, emotion_result.matched_keyword);
        }
        return context;
    }

    const ScenarioResult scenario_result = scenario_detector_->Detect(text);
    context.scenario = scenario_result.scenario;
    for (const std::string& keyword : scenario_result.matched_keywords) {
        AppendDistinct(&context.keywords, keyword);
    }
    if (!emotion_result.matched_keyword.empty()) {
        AppendDistinct(&context.keywords, emotion_result.matched_keyword);
    }

    if (context.scenario.empty() || !context.emotion.empty()) {
        return context;
    }

    if (scenario_result.emotion_hints.size() == 1) {
        context.emotion = NormalizeEmotion(scenario_result.emotion_hints.front());
        context.intensity = 1.0;
    }
    return context;
}

} // namespace nian::input::expression