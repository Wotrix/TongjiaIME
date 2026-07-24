// nian-ime-core/src/input/decoder/path.h
// Path definition for decoder

#ifndef NIAN_INPUT_DECODER_PATH_H_
#define NIAN_INPUT_DECODER_PATH_H_

#include <cstddef>
#include <string>
#include <vector>

namespace nian::input::decoder {

// A single step in the path
struct PathStep {
    size_t start;           // Start position in pinyin string
    size_t end;             // End position in pinyin string
    std::string pinyin;     // Pinyin for this step (e.g., "nihao")
    std::string word;       // Selected word (e.g., "你好")
    uint32_t frequency;     // Word frequency
    double probability;     // Path probability up to this step

    PathStep(size_t s, size_t e, std::string p, std::string w, uint32_t freq, double prob)
        : start(s), end(e), pinyin(std::move(p)), word(std::move(w)), frequency(freq), probability(prob) {}
};

// A complete path through the DAG
struct Path {
    std::vector<PathStep> steps;
    double total_score;

    Path() : total_score(0.0) {}

    void add_step(const PathStep& step) {
        steps.push_back(step);
        total_score += step.probability;
    }

    // Get the full sentence
    std::string sentence() const {
        std::string result;
        for (const auto& step : steps) {
            result += step.word;
        }
        return result;
    }

    // Get the pinyin segmentation
    std::string segmentation() const {
        std::string result;
        for (size_t i = 0; i < steps.size(); ++i) {
            if (i > 0) result += "'";
            result += steps[i].pinyin;
        }
        return result;
    }
};

} // namespace nian::input::decoder

#endif // NIAN_INPUT_DECODER_PATH_H_
