// nian-ime-core/src/base/unicode.h





#ifndef NIAN_BASE_UNICODE_H_
#define NIAN_BASE_UNICODE_H_

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string>
#include <string_view>
#include <vector>



namespace nian::base {


std::u32string Utf8ToUtf32(std::string_view utf8);

// UTF-32 → UTF-8
std::string Utf32ToUtf8(std::u32string_view utf32);


std::u16string Utf8ToUtf16(std::string_view utf8);

// UTF-16 → UTF-8
std::string Utf16ToUtf8(std::u16string_view utf16);


size_t Utf8Length(std::string_view utf8);


std::string Utf8Substring(std::string_view utf8, size_t start, size_t len);


using Utf8CharCallback = void(*)(const char* ch, size_t byte_len, size_t index, void* user_data);
void Utf8ForEachChar(std::string_view utf8, Utf8CharCallback callback, void* user_data);

} // namespace nian::base

#endif // NIAN_BASE_UNICODE_H_
