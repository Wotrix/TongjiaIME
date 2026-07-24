// nian-ime-core/src/input/userdict/user_entry.h
// User-learned word entry

#ifndef NIAN_INPUT_USERDICT_USER_ENTRY_H_
#define NIAN_INPUT_USERDICT_USER_ENTRY_H_

#include <cstdint>
#include <string>

namespace nian::input::userdict {

struct UserEntry {
    std::string word;
    std::string pinyin;
    uint32_t usage_count = 0;
    uint64_t last_used_timestamp = 0; // Unix epoch milliseconds
};

} // namespace nian::input::userdict

#endif // NIAN_INPUT_USERDICT_USER_ENTRY_H_
