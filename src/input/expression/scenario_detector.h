#ifndef NIAN_INPUT_EXPRESSION_SCENARIO_DETECTOR_H_
#define NIAN_INPUT_EXPRESSION_SCENARIO_DETECTOR_H_

#include <string>
#include <vector>

namespace nian::input::expression {

struct ScenarioResult {
    std::string scenario;
    std::vector<std::string> matched_keywords;
    std::vector<std::string> emotion_hints;
    double confidence = 0.0;
};

class ScenarioDetector {
public:
    bool LoadFromJsonFile(const std::string& path, std::string* error = nullptr);
    ScenarioResult Detect(const std::string& text) const;

private:
    struct Rule {
        std::string name;
        std::vector<std::string> keywords;
        std::vector<std::vector<std::string>> compound_patterns;
        std::vector<std::string> negative_keywords;
        std::vector<std::string> emotion_hints;
        double minimum_confidence = 0.0;
    };

    std::vector<Rule> rules_;
};

} // namespace nian::input::expression

#endif