// nian-ime-core/src/input/userdict/user_dictionary.h
// User dictionary learning interface and storage-backed implementation

#ifndef NIAN_INPUT_USERDICT_USER_DICTIONARY_H_
#define NIAN_INPUT_USERDICT_USER_DICTIONARY_H_

#include "input/userdict/user_dictionary_storage.h"

#include <cstdint>
#include <functional>
#include <memory>
#include <optional>
#include <string>
#include <string_view>
#include <unordered_map>

namespace nian::input::userdict {

class IUserDictionary {
public:
    virtual ~IUserDictionary() = default;

    virtual void learn(std::string_view word, std::string_view pinyin) = 0;
    virtual uint32_t get_frequency(std::string_view word) const = 0;
};

// In-memory user dictionary with optional injected persistence. IUserDictionary
// remains storage-agnostic so CandidateRanker does not depend on persistence.
class UserDictionary final : public IUserDictionary {
public:
    // Returns Unix epoch milliseconds. It is a wall clock and is not required
    // to be monotonic; it is persisted for future recency models.
    using Clock = std::function<uint64_t()>;
    using AtomicReplace =
        std::function<bool(const std::string& temporary, const std::string& target)>;

    explicit UserDictionary(Clock clock = {});
    explicit UserDictionary(
        std::shared_ptr<IUserDictionaryStorage> storage,
        Clock clock = {});
    explicit UserDictionary(
        std::string path,
        Clock clock = {},
        AtomicReplace atomic_replace = {});

    void learn(std::string_view word, std::string_view pinyin) override;
    uint32_t get_frequency(std::string_view word) const override;
    std::optional<UserEntry> get_entry(std::string_view word) const;

    bool load();
    bool save() const;
    bool last_load_succeeded() const { return last_load_succeeded_; }

private:
    Clock clock_;
    std::shared_ptr<IUserDictionaryStorage> storage_;
    bool last_load_succeeded_ = true;
    std::unordered_map<std::string, UserEntry> entries_;
};

} // namespace nian::input::userdict

#endif // NIAN_INPUT_USERDICT_USER_DICTIONARY_H_
