// nian-ime-core/src/input/userdict/memory_storage.cpp
// In-memory user dictionary storage implementation

#include "input/userdict/memory_storage.h"

namespace nian::input::userdict {

bool MemoryStorage::Load(std::vector<UserEntry>& entries) {
    entries = entries_;
    return true;
}

bool MemoryStorage::Save(const std::vector<UserEntry>& entries) {
    entries_ = entries;
    return true;
}

} // namespace nian::input::userdict
