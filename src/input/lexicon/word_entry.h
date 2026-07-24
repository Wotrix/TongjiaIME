// nian-ime-core/src/input/lexicon/word_entry.h
// Core word entry data structure for the lexicon module

#ifndef NIAN_INPUT_LEXICON_WORD_ENTRY_H_
#define NIAN_INPUT_LEXICON_WORD_ENTRY_H_

#include <cstdint>
#include <string>
#include <vector>

namespace nian::input::lexicon {

// A single word entry in the lexicon
// Designed for extensibility: user frequency, source tags, etc.
struct WordEntry {
    std::string word;                     // Chinese word/phrase (e.g. "你好")
    std::vector<std::string> pinyin_list; // Per-syllable pinyin (e.g. ["ni", "hao"])
    uint32_t frequency = 0;               // Word frequency (higher = more common)
    uint32_t user_frequency = 0;          // User-specific frequency (for learning)
    uint32_t flags = 0;                   // Bit flags for source tags, etc.

    WordEntry() = default;

    WordEntry(std::string w, std::vector<std::string> py, uint32_t freq)
        : word(std::move(w)), pinyin_list(std::move(py)), frequency(freq) {}

    // Build concatenated pinyin from pinyin_list
    // e.g., ["ni", "hao"] -> "nihao"
    std::string full_pinyin() const {
        std::string result;
        for (const auto& s : pinyin_list) {
            result += s;
        }
        return result;
    }

    // Equality comparison
    bool operator==(const WordEntry& other) const {
        return word == other.word && frequency == other.frequency;
    }
};

} // namespace nian::input::lexicon

#endif // NIAN_INPUT_LEXICON_WORD_ENTRY_H_
