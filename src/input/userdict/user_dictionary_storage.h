// nian-ime-core/src/input/userdict/user_dictionary_storage.h
// Cross-platform persistence abstraction for user dictionary entries

#ifndef NIAN_INPUT_USERDICT_USER_DICTIONARY_STORAGE_H_
#define NIAN_INPUT_USERDICT_USER_DICTIONARY_STORAGE_H_

#include "input/userdict/user_entry.h"

#include <vector>

namespace nian::input::userdict {

class IUserDictionaryStorage {
public:
    virtual ~IUserDictionaryStorage() = default;

    virtual bool Load(std::vector<UserEntry>& entries) = 0;
    virtual bool Save(const std::vector<UserEntry>& entries) = 0;
};

} // namespace nian::input::userdict

#endif // NIAN_INPUT_USERDICT_USER_DICTIONARY_STORAGE_H_
