// nian-ime-core/src/input/userdict/user_dictionary.cpp
// User dictionary learning and storage integration implementation

#include "input/userdict/user_dictionary.h"

#include "input/userdict/file_storage.h"

#include <chrono>
#include <limits>
#include <utility>
#include <vector>

namespace nian::input::userdict {
namespace {

uint64_t system_now_millis() {
    const auto now = std::chrono::system_clock::now().time_since_epoch();
    return static_cast<uint64_t>(
        std::chrono::duration_cast<std::chrono::milliseconds>(now).count());
}

UserDictionary::Clock make_clock(UserDictionary::Clock clock) {
    return clock ? std::move(clock) : UserDictionary::Clock(system_now_millis);
}

bool is_persistable_field(std::string_view value) {
    return !value.empty() && value.find_first_of("\t\r\n") == std::string_view::npos;
}

} // namespace

UserDictionary::UserDictionary(Clock clock)
    : clock_(make_clock(std::move(clock))) {}

UserDictionary::UserDictionary(
    std::shared_ptr<IUserDictionaryStorage> storage,
    Clock clock)
    : clock_(make_clock(std::move(clock))),
      storage_(std::move(storage)) {
    (void)load();
}

UserDictionary::UserDictionary(
    std::string path,
    Clock clock,
    AtomicReplace atomic_replace)
    : UserDictionary(
          path.empty()
              ? std::shared_ptr<IUserDictionaryStorage>{}
              : std::make_shared<FileStorage>(std::move(path), std::move(atomic_replace)),
          std::move(clock)) {}

void UserDictionary::learn(std::string_view word, std::string_view pinyin) {
    if (!is_persistable_field(word) || !is_persistable_field(pinyin)) {
        return;
    }

    auto [iterator, inserted] = entries_.try_emplace(std::string(word));
    UserEntry& entry = iterator->second;

    if (inserted) {
        entry.word = std::string(word);
    }
    entry.pinyin = std::string(pinyin);

    if (entry.usage_count < std::numeric_limits<uint32_t>::max()) {
        ++entry.usage_count;
    }
    entry.last_used_timestamp = clock_();
}

uint32_t UserDictionary::get_frequency(std::string_view word) const {
    const auto iterator = entries_.find(std::string(word));
    if (iterator == entries_.end()) {
        return 0;
    }
    return iterator->second.usage_count;
}

std::optional<UserEntry> UserDictionary::get_entry(std::string_view word) const {
    const auto iterator = entries_.find(std::string(word));
    if (iterator == entries_.end()) {
        return std::nullopt;
    }
    return iterator->second;
}

bool UserDictionary::load() {
    if (!storage_) {
        entries_.clear();
        last_load_succeeded_ = true;
        return true;
    }

    std::vector<UserEntry> loaded_entries;
    if (!storage_->Load(loaded_entries)) {
        last_load_succeeded_ = false;
        return false;
    }

    std::unordered_map<std::string, UserEntry> loaded_by_word;
    for (UserEntry& entry : loaded_entries) {
        loaded_by_word[entry.word] = std::move(entry);
    }

    entries_.swap(loaded_by_word);
    last_load_succeeded_ = true;
    return true;
}

bool UserDictionary::save() const {
    if (!storage_ || !last_load_succeeded_) {
        return false;
    }

    std::vector<UserEntry> entries;
    entries.reserve(entries_.size());
    for (const auto& item : entries_) {
        entries.push_back(item.second);
    }
    return storage_->Save(entries);
}

} // namespace nian::input::userdict
