// nian-ime-core/src/input/pinyin/normalize/normalize.cpp
// Input normalization implementation

#include "input/pinyin/normalize/normalize.h"
#include <cctype>

namespace nian::input::pinyin {

bool is_valid_pinyin_char(char c) {
    return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || c == '\'';
}

std::string normalize(const std::string& input) {
    std::string result;
    result.reserve(input.size());

    for (char c : input) {
        if (c >= 'A' && c <= 'Z') {
            // Convert uppercase to lowercase
            result.push_back(c - 'A' + 'a');
        } else if (c >= 'a' && c <= 'z') {
            // Keep lowercase
            result.push_back(c);
        } else if (c == '\'') {
            // Keep apostrophe as syllable separator
            result.push_back(c);
        }
        // Skip spaces and illegal characters
    }

    return result;
}

} // namespace nian::input::pinyin
