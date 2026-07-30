#ifndef NIAN_INPUT_EXPRESSION_EMOTION_DETECTOR_H_
#define NIAN_INPUT_EXPRESSION_EMOTION_DETECTOR_H_

#include <string>
#include <unordered_map>
#include <vector>
#include <utility>

namespace nian::input::expression {

struct EmotionResult {
    std::string emotion;
    std::string matched_keyword;
    double confidence = 0.0;
    double intensity = 1.0;
};

class EmotionDetector {
public:
    EmotionDetector() = default;

    void AddEmotionKeyword(const std::string& emotion,
                           const std::string& keyword);
    void AddCompoundPattern(const std::string& emotion,
                            const std::string& pattern);

    EmotionResult Detect(const std::string& text) const;

private:
    double detect_intensity(const std::string& text) const;
    std::unordered_map<std::string,
        std::vector<std::pair<std::string, double>>> keywords_;
    std::unordered_map<std::string,
        std::vector<std::string>> compounds_;
};

} // namespace nian::input::expression

#endif
