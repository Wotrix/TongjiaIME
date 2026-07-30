#ifndef NIAN_INPUT_EXPRESSION_EXPRESSION_CONTEXT_ANALYZER_H_
#define NIAN_INPUT_EXPRESSION_EXPRESSION_CONTEXT_ANALYZER_H_

#include "input/expression/emotion_detector.h"
#include "input/expression/expression_context.h"

#include <string>

namespace nian::input::expression {

class ScenarioDetector;

class ExpressionContextAnalyzer {
public:
    bool LoadEmotionRulesFromJsonFile(const std::string& path,
                                      std::string* error = nullptr);
    void SetScenarioDetector(const ScenarioDetector* detector);
    ExpressionContext Analyze(const std::string& text) const;

private:
    EmotionDetector emotion_detector_;
    const ScenarioDetector* scenario_detector_ = nullptr;
};

} // namespace nian::input::expression

#endif