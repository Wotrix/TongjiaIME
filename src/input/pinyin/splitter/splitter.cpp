// nian-ime-core/src/input/pinyin/splitter/splitter.cpp
// Multi-path pinyin splitter implementation

#include "input/pinyin/splitter/splitter.h"
#include "input/pinyin/syllable/trie.h"
#include "input/pinyin/normalize/normalize.h"
#include <algorithm>
#include <unordered_map>

namespace nian::input::pinyin {

// Default syllable trie (singleton)
static SyllableTrie& get_trie() {
    static SyllableTrie trie;
    return trie;
}

// Iterative DP-based multi-path splitter
class MultiPathSplitter : public IPinyinSplitter {
public:
    std::vector<Segmentation> split(const std::string& input, size_t max_paths) override {
        std::string normalized = normalize(input);
        if (normalized.empty()) return {};

        // Split by apostrophes first
        auto parts = split_by_apostrophe(normalized);

        // Generate segmentations for each part
        std::vector<Segmentation> result;
        result.push_back(Segmentation());  // Start with empty path

        for (const auto& part : parts) {
            auto part_segmentations = split_part_dp(part, max_paths);
            if (part_segmentations.empty()) {
                // No valid segmentation for this part, skip
                continue;
            }

            // Combine with existing paths
            std::vector<Segmentation> combined;
            for (const auto& existing : result) {
                for (const auto& part_seg : part_segmentations) {
                    combined.push_back(existing);
                    combined.back().insert(combined.back().end(),
                                          part_seg.begin(), part_seg.end());
                    if (combined.size() >= max_paths) break;
                }
                if (combined.size() >= max_paths) break;
            }
            result = std::move(combined);
            if (result.size() >= max_paths) {
                result.resize(max_paths);
                break;
            }
        }

        return result;
    }

private:
    // Split string by apostrophe
    static std::vector<std::string> split_by_apostrophe(const std::string& str) {
        std::vector<std::string> parts;
        size_t start = 0;
        size_t pos;
        while ((pos = str.find('\'')) != std::string::npos) {
            if (pos > start) {
                parts.push_back(str.substr(start, pos - start));
            }
            start = pos + 1;
        }
        if (start < str.size()) {
            parts.push_back(str.substr(start));
        }
        return parts;
    }

    // Iterative DP: split a single part into multiple segmentations
    // dp[i] = list of segmentations for substring [0, i)
    std::vector<Segmentation> split_part_dp(const std::string& part, size_t max_paths) {
        const SyllableTrie& trie = get_trie();
        const size_t n = part.size();

        if (n == 0) return {};

        // dp[i] stores segmentations for part[0..i)
        std::vector<std::vector<Segmentation>> dp(n + 1);
        dp[0].push_back(Segmentation());  // Empty segmentation for empty prefix

        // Fill dp table
        for (size_t i = 0; i < n; ++i) {
            if (dp[i].empty()) continue;  // No valid segmentation to reach position i

            // Try all syllable lengths starting at position i
            for (size_t len = 1; len <= 6 && i + len <= n; ++len) {
                std::string syllable = part.substr(i, len);

                if (trie.contains(syllable)) {
                    // Extend each segmentation at position i
                    for (const auto& seg : dp[i]) {
                        Segmentation new_seg = seg;
                        new_seg.emplace_back(i, i + len, syllable);
                        dp[i + len].push_back(std::move(new_seg));

                        // Limit paths at each position to prevent explosion
                        if (dp[i + len].size() >= max_paths) break;
                    }
                }

                // Early exit if we have enough paths
                if (dp[i + len].size() >= max_paths) break;
            }
        }

        return dp[n];
    }
};

std::unique_ptr<IPinyinSplitter> CreateSplitter() {
    return std::make_unique<MultiPathSplitter>();
}

} // namespace nian::input::pinyin
