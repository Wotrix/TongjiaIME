#include "input/expression/emotion_detector.h"

#include <algorithm>
#include <string>

namespace nian::input::expression {

void EmotionDetector::AddEmotionKeyword(
    const std::string& emotion,
    const std::string& keyword) {
    keywords_[emotion].push_back({keyword, 1.0});
}

void EmotionDetector::AddCompoundPattern(
    const std::string& emotion,
    const std::string& pattern) {
    compounds_[emotion].push_back(pattern);
}

double EmotionDetector::detect_intensity(const std::string& text) const {
    double intensity = 1.0;

    const std::string degree_words[] = {
        "很", "非常", "超级", "太", "真的", "特别",
        "好", "真", "极", "十分", "相当", "极其",
    };

    for (const auto& dw : degree_words) {
        if (text.find(dw) != std::string::npos) {
            intensity += 0.3;
        }
    }

    const std::string mood_particles[] = {"啊", "呀", "啦", "吧", "嘛", "呢"};
    for (const auto& mp : mood_particles) {
        if (text.size() >= mp.size() &&
            text.substr(text.size() - mp.size()) == mp) {
            intensity += 0.2;
            break;
        }
    }

    if (text.find("!!") != std::string::npos) {
        intensity += 0.5;
    } else if (text.find("!") != std::string::npos) {
        intensity += 0.2;
    }
    if (text.find("？？") != std::string::npos ||
        text.find("?!") != std::string::npos) {
        intensity += 0.3;
    }

    return std::min(intensity, 3.0);
}

EmotionResult EmotionDetector::Detect(const std::string& text) const {
    EmotionResult best;
    best.confidence = 0.0;
    best.intensity = 1.0;

    for (const auto& comp_pair : compounds_) {
        const std::string& emotion = comp_pair.first;
        for (const std::string& pattern : comp_pair.second) {
            if (text.find(pattern) != std::string::npos) {
                double conf = 1.2;
                if (best.confidence < conf) {
                    best.emotion = emotion;
                    best.matched_keyword = pattern;
                    best.confidence = conf;
                }
            }
        }
    }

    for (const auto& kw_pair : keywords_) {
        const std::string& emotion = kw_pair.first;
        for (const auto& kw : kw_pair.second) {
            const std::string& keyword = kw.first;
            double weight = kw.second;
            if (text.find(keyword) != std::string::npos) {
                double confidence = weight;
                if (keyword.length() >= 2) {
                    confidence *= 1.5;
                }
                if (best.confidence < confidence) {
                    best.emotion = emotion;
                    best.matched_keyword = keyword;
                    best.confidence = confidence;
                }
            }
        }
    }

    if (best.confidence >= 0.5) {
        best.intensity = detect_intensity(text);
    }

    return best;
}

} // namespace nian::input::expression
