#include "input/analyzer/normalization/normalizer.h"

#include "input/pinyin/normalize/normalize.h"

#include <cstddef>
#include <cstdint>
#include <limits>
#include <string>
#include <string_view>
#include <vector>

namespace nian::input::analyzer {
namespace {

struct Utf8Token {
    uint32_t codepoint = 0;
    size_t byte_count = 0;
    bool valid = false;
};

bool IsContinuationByte(unsigned char byte) {
    return byte >= 0x80U && byte <= 0xbfU;
}

bool HasContinuationBytes(std::string_view input, size_t offset, size_t count) {
    if (count > input.size() - offset) {
        return false;
    }

    for (size_t index = 0; index < count; ++index) {
        if (!IsContinuationByte(static_cast<unsigned char>(input[offset + index]))) {
            return false;
        }
    }
    return true;
}

Utf8Token DecodeUtf8(std::string_view input, size_t offset) {
    const unsigned char first = static_cast<unsigned char>(input[offset]);
    if (first < 0x80U) {
        return {first, 1, true};
    }

    if (first >= 0xc2U && first <= 0xdfU &&
        HasContinuationBytes(input, offset + 1, 1)) {
        const unsigned char second = static_cast<unsigned char>(input[offset + 1]);
        return {static_cast<uint32_t>(((first & 0x1fU) << 6U) | (second & 0x3fU)), 2, true};
    }

    if (first >= 0xe0U && first <= 0xefU &&
        HasContinuationBytes(input, offset + 1, 2)) {
        const unsigned char second = static_cast<unsigned char>(input[offset + 1]);
        if ((first != 0xe0U || second >= 0xa0U) &&
            (first != 0xedU || second <= 0x9fU)) {
            const unsigned char third = static_cast<unsigned char>(input[offset + 2]);
            return {static_cast<uint32_t>(((first & 0x0fU) << 12U) |
                                          ((second & 0x3fU) << 6U) |
                                          (third & 0x3fU)),
                    3,
                    true};
        }
    }

    if (first >= 0xf0U && first <= 0xf4U &&
        HasContinuationBytes(input, offset + 1, 3)) {
        const unsigned char second = static_cast<unsigned char>(input[offset + 1]);
        if ((first != 0xf0U || second >= 0x90U) &&
            (first != 0xf4U || second <= 0x8fU)) {
            const unsigned char third = static_cast<unsigned char>(input[offset + 2]);
            const unsigned char fourth = static_cast<unsigned char>(input[offset + 3]);
            return {static_cast<uint32_t>(((first & 0x07U) << 18U) |
                                          ((second & 0x3fU) << 12U) |
                                          ((third & 0x3fU) << 6U) |
                                          (fourth & 0x3fU)),
                    4,
                    true};
        }
    }

    size_t byte_count = 1;
    while (offset + byte_count < input.size() &&
           IsContinuationByte(static_cast<unsigned char>(input[offset + byte_count]))) {
        ++byte_count;
    }
    return {0, byte_count, false};
}

bool IsWhitespace(uint32_t codepoint) {
    return codepoint == 0x09U || codepoint == 0x0aU || codepoint == 0x0bU ||
           codepoint == 0x0cU || codepoint == 0x0dU || codepoint == 0x20U ||
           codepoint == 0x00a0U || codepoint == 0x3000U;
}

bool IsApostrophe(uint32_t codepoint) {
    return codepoint == 0x0027U || codepoint == 0x2018U || codepoint == 0x2019U ||
           codepoint == 0x02bcU || codepoint == 0xff07U;
}

bool IsAsciiLetter(uint32_t codepoint) {
    return (codepoint >= static_cast<uint32_t>('A') &&
            codepoint <= static_cast<uint32_t>('Z')) ||
           (codepoint >= static_cast<uint32_t>('a') &&
            codepoint <= static_cast<uint32_t>('z'));
}

void SetRawBoundaries(std::vector<uint32_t>* raw_to_normalized,
                      size_t raw_offset,
                      size_t byte_count,
                      uint32_t normalized_offset) {
    for (size_t index = 1; index <= byte_count; ++index) {
        (*raw_to_normalized)[raw_offset + index] = normalized_offset;
    }
}

} // namespace

NormalizedInput NormalizeInput(const InputSnapshot& input) {
    NormalizedInput result;
    const std::string_view raw_input = input.raw_input;
    if (raw_input.size() > std::numeric_limits<uint32_t>::max()) {
        result.normalized_to_raw.push_back(0);
        result.raw_to_normalized.push_back(0);
        return result;
    }

    result.raw_to_normalized.assign(raw_input.size() + 1, 0);

    std::string canonical_input;
    canonical_input.reserve(raw_input.size());
    result.normalized_to_raw.reserve(raw_input.size() + 1);

    for (size_t raw_offset = 0; raw_offset < raw_input.size();) {
        const Utf8Token token = DecodeUtf8(raw_input, raw_offset);
        const uint32_t normalized_offset =
            static_cast<uint32_t>(canonical_input.size());
        SetRawBoundaries(&result.raw_to_normalized,
                         raw_offset,
                         token.byte_count,
                         normalized_offset);

        char canonical_character = '\0';
        if (token.valid && IsAsciiLetter(token.codepoint)) {
            canonical_character = static_cast<char>(token.codepoint);
        } else if (token.valid && IsApostrophe(token.codepoint)) {
            canonical_character = '\'';
        } else if (!token.valid || !IsWhitespace(token.codepoint)) {
            ++result.invalid_character_count;
        }

        if (canonical_character != '\0') {
            canonical_input.push_back(canonical_character);
            result.normalized_to_raw.push_back(static_cast<uint32_t>(raw_offset));
            result.raw_to_normalized[raw_offset + token.byte_count] =
                static_cast<uint32_t>(canonical_input.size());
        }

        raw_offset += token.byte_count;
    }

    result.normalized_input = nian::input::pinyin::normalize(canonical_input);
    result.normalized_to_raw.push_back(static_cast<uint32_t>(raw_input.size()));
    for (size_t index = 0; index < result.normalized_input.size(); ++index) {
        if (result.normalized_input[index] == '\'') {
            result.hard_boundaries.push_back(static_cast<uint32_t>(index));
        }
    }

    return result;
}

} // namespace nian::input::analyzer
