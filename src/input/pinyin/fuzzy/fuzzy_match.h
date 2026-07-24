// nian-ime-core/src/input/pinyin/fuzzy/fuzzy_match.h
// Fuzzy pinyin matching support

#ifndef NIAN_INPUT_PINYIN_FUZZY_MATCH_H_
#define NIAN_INPUT_PINYIN_FUZZY_MATCH_H_

#include <string>
#include <vector>

namespace nian::input::pinyin {

// Fuzzy matching configuration
struct FuzzyConfig {
    bool enable_zh_z = true;   // zh ↔ z
    bool enable_ch_c = true;   // ch ↔ c
    bool enable_sh_s = true;   // sh ↔ s
    bool enable_l_n = true;    // l ↔ n
    bool enable_f_h = true;    // f ↔ h
    bool enable_ang_an = true; // ang ↔ an (final)
    bool enable_eng_en = true; // eng ↔ en
    bool enable_ing_in = true; // ing ↔ in
};

// Generate fuzzy variants of a syllable
// e.g., "sijia" -> ["sijia", "shijia"]
std::vector<std::string> generate_fuzzy_variants(
    const std::string& syllable,
    const FuzzyConfig& config = FuzzyConfig{});

// Check if two syllables are fuzzy matches
bool is_fuzzy_match(const std::string& a, const std::string& b,
                    const FuzzyConfig& config = FuzzyConfig{});

} // namespace nian::input::pinyin

#endif // NIAN_INPUT_PINYIN_FUZZY_MATCH_H_
