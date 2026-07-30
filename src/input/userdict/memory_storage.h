// nian-ime-core/src/input/userdict/memory_storage.h
// In-memory user dictionary storage for tests and host-managed persistence

#ifndef NIAN_INPUT_USERDICT_MEMORY_STORAGE_H_
#define NIAN_INPUT_USERDICT_MEMORY_STORAGE_H_

#include "input/userdict/user_dictionary_storage.h"

#include <vector>

namespace nian::input::userdict {

class MemoryStorage final : public IUserDictionaryStorage {
public:
    bool Load(std::vector<UserEntry>& entries) override;
    bool Save(const std::vector<UserEntry>& entries) override;

private:
    std::vector<UserEntry> entries_;
};

} // namespace nian::input::userdict

#endif // NIAN_INPUT_USERDICT_MEMORY_STORAGE_H_
