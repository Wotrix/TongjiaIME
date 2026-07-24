// nian-ime-core/src/input/pinyin/fuzzy/fuzzy_match.cpp
// Fuzzy pinyin matching implementation

#include "input/pinyin/fuzzy/fuzzy_match.h"
#include <algorithm>

namespace nian::input::pinyin {

// Initial consonant fuzzy pairs (ordered: standard -> variant)
static const std::vector<std::pair<std::string, std::string>> kInitialFuzzyPairs = {
    {"zh", "z"},
    {"ch", "c"},
    {"sh", "s"},
};

// Final fuzzy pairs (ordered: standard -> variant)
static const std::vector<std::pair<std::string, std::string>> kFinalFuzzyPairs = {
    {"ang", "an"},
    {"eng", "en"},
    {"ing", "in"},
};

std::vector<std::string> generate_fuzzy_variants(
    const std::string& syllable,
    const FuzzyConfig& config) {

    std::vector<std::string> results;
    results.push_back(syllable);  // Original

    // Generate initial consonant variants (bidirectional)
    for (const auto& [standard, variant] : kInitialFuzzyPairs) {
        // Case 1: syllable starts with standard (e.g., "zh" → "z")
        if (config.enable_zh_z || (standard != "zh" && standard != "ch" && standard != "sh")) {
            if (syllable.size() >= standard.size() &&
                syllable.compare(0, standard.size(), standard) == 0) {
                std::string variant_syl = variant + syllable.substr(standard.size());
                results.push_back(std::move(variant_syl));
            }
        }

        // Case 2: syllable starts with variant (e.g., "s" → "sh")
        if (config.enable_zh_z || (standard != "zh" && standard != "ch" && standard != "sh")) {
            if (syllable.size() >= variant.size() &&
                syllable.compare(0, variant.size(), variant) == 0) {
                std::string variant_syl = standard + syllable.substr(variant.size());
                results.push_back(std::move(variant_syl));
            }
        }
    }

    // ... rest of the code

    // Generate final variants
    for (const auto& [standard, variant] : kFinalFuzzyPairs) {
        if (syllable.size() >= standard.size() &&
            syllable.compare(syllable.size() - standard.size(), standard.size(), standard) == 0) {
            // Replace standard with variant
            std::string variant_syl = syllable.substr(0, syllable.size() - standard.size()) + variant;
            results.push_back(std::move(variant_syl));
        }
    }

    // Handle l/n and f/h (single character replacements)
    for (size_t i = 0; i < syllable.size(); ++i) {
        if (config.enable_l_n) {
            if (syllable[i] == 'l') {
                std::string variant_syl = syllable;
                variant_syl[i] = 'n';
                results.push_back(std::move(variant_syl));
            } else if (syllable[i] == 'n') {
                std::string variant_syl = syllable;
                variant_syl[i] = 'l';
                results.push_back(std::move(variant_syl));
            }
        }
        if (config.enable_f_h) {
            if (syllable[i] == 'f') {
                std::string variant_syl = syllable;
                variant_syl[i] = 'h';
                results.push_back(std::move(variant_syl));
            } else if (syllable[i] == 'h') {
                std::string variant_syl = syllable;
                variant_syl[i] = 'f';
                results.push_back(std::move(variant_syl));
            }
        }
    }

    // Remove duplicates
    std::sort(results.begin(), results.end());
    results.erase(std::unique(results.begin(), results.end()), results.end());

    return results;
}

bool is_fuzzy_match(const std::string& a, const std::string& b,
                    const FuzzyConfig& config) {
    if (a == b) return true;

    // Check if a can be transformed to b via fuzzy rules
    auto variants = generate_fuzzy_variants(a, config);
    return std::find(variants.begin(), variants.end(), b) != variants.end();
}

} // namespace nian::input::pinyin
