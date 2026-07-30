// nian-ime-core/src/input/userdict/file_storage.h
// TSV-backed user dictionary storage for desktop hosts

#ifndef NIAN_INPUT_USERDICT_FILE_STORAGE_H_
#define NIAN_INPUT_USERDICT_FILE_STORAGE_H_

#include "input/userdict/user_dictionary_storage.h"

#include <functional>
#include <string>
#include <vector>

namespace nian::input::userdict {

class FileStorage final : public IUserDictionaryStorage {
public:
    using AtomicReplace =
        std::function<bool(const std::string& temporary, const std::string& target)>;

    explicit FileStorage(std::string path, AtomicReplace atomic_replace = {});

    bool Load(std::vector<UserEntry>& entries) override;
    bool Save(const std::vector<UserEntry>& entries) override;

private:
    std::string path_;
    AtomicReplace atomic_replace_;
};

} // namespace nian::input::userdict

#endif // NIAN_INPUT_USERDICT_FILE_STORAGE_H_
