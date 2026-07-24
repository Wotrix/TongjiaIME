// nian-ime-core/src/input/pinyin/splitter/splitter.h
// Multi-path pinyin splitter (modern IME candidate generator)

#ifndef NIAN_INPUT_PINYIN_SPLITTER_H_
#define NIAN_INPUT_PINYIN_SPLITTER_H_

#include <cstddef>
#include <memory>
#include <string>
#include <vector>

namespace nian::input::pinyin {

// A single syllable node in segmentation
struct SyllableNode {
    size_t start;           // Start position in input
    size_t end;             // End position in input
    std::string raw;        // Raw pinyin (e.g., "ni")
    std::string normalized; // Normalized pinyin
    bool fuzzy = false;     // Generated from fuzzy matching
    double cost = 0.0;      // Segmentation cost (lower = better)

    SyllableNode(size_t s, size_t e, std::string p, bool f = false, double c = 0.0)
        : start(s), end(e), raw(std::move(p)), normalized(raw), fuzzy(f), cost(c) {}
};

// One complete segmentation path
using Segmentation = std::vector<SyllableNode>;

// Pinyin splitter interface
class IPinyinSplitter {
public:
    virtual ~IPinyinSplitter() = default;

    // Generate all possible segmentation paths
    // Input: raw pinyin string (e.g., "nihao")
    // Output: list of possible segmentations
    virtual std::vector<Segmentation> split(
        const std::string& input,
        size_t max_paths = 50
    ) = 0;
};

// Factory function
std::unique_ptr<IPinyinSplitter> CreateSplitter();

} // namespace nian::input::pinyin

#endif // NIAN_INPUT_PINYIN_SPLITTER_H_
