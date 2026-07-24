// nian-ime-core/src/input/lexicon/loader.h
// Text-based dictionary file loader

#ifndef NIAN_INPUT_LEXICON_LOADER_H_
#define NIAN_INPUT_LEXICON_LOADER_H_

#include "input/lexicon/word_entry.h"
#include <cstddef>
#include <string>
#include <vector>

namespace nian::input::lexicon {

// Result of loading a dictionary file
struct LoadResult {
    std::vector<WordEntry> entries;   // Successfully parsed entries
    size_t lines_loaded = 0;          // Total lines processed
    size_t lines_skipped = 0;         // Lines skipped (parse errors)
    std::vector<std::string> errors;  // Error messages for skipped lines
};

// Load word entries from a text dictionary file
//
// Format (one entry per line):
//   词语 pinyin1 pinyin2 ... frequency
//
// Example:
//   你好 ni hao 100000
//   中国 zhong guo 90000
//
// Rules:
//   - First token: Chinese word (UTF-8)
//   - Middle tokens: per-syllable pinyin
//   - Last token: integer frequency
//   - Lines starting with # are comments (skipped)
//   - Empty lines are skipped
//   - Malformed lines are skipped and recorded
LoadResult load_text_dict(const std::string& filepath);

} // namespace nian::input::lexicon

#endif // NIAN_INPUT_LEXICON_LOADER_H_
