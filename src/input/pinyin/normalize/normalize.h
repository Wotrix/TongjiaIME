// nian-ime-core/src/input/pinyin/normalize/normalize.h
// Input normalization for pinyin input

#ifndef NIAN_INPUT_PINYIN_NORMALIZE_H_
#define NIAN_INPUT_PINYIN_NORMALIZE_H_

#include <string>

namespace nian::input::pinyin {

// Normalize raw input to standard pinyin format
// - Convert to lowercase
// - Remove spaces
// - Keep apostrophes (') as syllable separators
// - Remove illegal characters (non-alpha, non-apostrophe)
std::string normalize(const std::string& input);

// Check if character is valid pinyin character
bool is_valid_pinyin_char(char c);

} // namespace nian::input::pinyin

#endif // NIAN_INPUT_PINYIN_NORMALIZE_H_
