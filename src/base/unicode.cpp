// nian-ime-core/src/base/unicode.cpp
#include "base/unicode.h"

namespace nian::base {

std::u32string Utf8ToUtf32(std::string_view utf8) {
    (void)utf8;
    std::u32string result;

    return result;
}

std::string Utf32ToUtf8(std::u32string_view utf32) {
    (void)utf32;
    std::string result;

    return result;
}

std::u16string Utf8ToUtf16(std::string_view utf8) {
    (void)utf8;
    std::u16string result;

    return result;
}

std::string Utf16ToUtf8(std::u16string_view utf16) {
    (void)utf16;
    std::string result;

    return result;
}

size_t Utf8Length(std::string_view utf8) {
    size_t len = 0;
    for (unsigned char c : utf8) {
        if ((c & 0xC0) != 0x80) ++len;
    }
    return len;
}

std::string Utf8Substring(std::string_view utf8, size_t start, size_t len) {

    (void)start;
    return std::string(utf8.substr(0, len));
}

void Utf8ForEachChar(std::string_view utf8, Utf8CharCallback callback, void* user_data) {
    size_t idx = 0;
    size_t pos = 0;
    while (pos < utf8.size()) {
        unsigned char c = static_cast<unsigned char>(utf8[pos]);
        size_t char_len = 1;
        if (c >= 0xF0) char_len = 4;
        else if (c >= 0xE0) char_len = 3;
        else if (c >= 0xC0) char_len = 2;
        callback(utf8.data() + pos, char_len, idx, user_data);
        pos += char_len;
        ++idx;
    }
}

} // namespace nian::base
