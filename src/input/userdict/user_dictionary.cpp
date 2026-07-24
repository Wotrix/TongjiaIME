// nian-ime-core/src/input/userdict/user_dictionary.cpp
// User dictionary learning and text persistence implementation

#include "input/userdict/user_dictionary.h"

#if defined(_WIN32)
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#endif

#include <algorithm>
#include <array>
#include <charconv>
#include <chrono>
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <limits>
#include <string_view>
#include <system_error>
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

bool split_persistence_line(
    std::string_view line,
    std::array<std::string_view, 4>& fields) {
    size_t start = 0;
    for (size_t index = 0; index < fields.size() - 1; ++index) {
        const size_t separator = line.find('\t', start);
        if (separator == std::string_view::npos) {
            return false;
        }
        fields[index] = line.substr(start, separator - start);
        start = separator + 1;
    }

    fields.back() = line.substr(start);
    return fields.back().find('\t') == std::string_view::npos;
}

template <typename Integer>
bool parse_integer(std::string_view text, Integer& value) {
    if (text.empty()) {
        return false;
    }

    const char* begin = text.data();
    const char* end = begin + text.size();
    const auto result = std::from_chars(begin, end, value);
    return result.ec == std::errc{} && result.ptr == end;
}

bool parse_persistence_line(std::string_view line, UserEntry& entry) {
    std::array<std::string_view, 4> fields;
    if (!split_persistence_line(line, fields) ||
        fields[0].empty() || fields[1].empty()) {
        return false;
    }

    uint32_t usage_count = 0;
    uint64_t last_used_timestamp = 0;
    if (!parse_integer(fields[2], usage_count) || usage_count == 0 ||
        !parse_integer(fields[3], last_used_timestamp)) {
        return false;
    }

    entry.word = std::string(fields[0]);
    entry.pinyin = std::string(fields[1]);
    entry.usage_count = usage_count;
    entry.last_used_timestamp = last_used_timestamp;
    return true;
}

bool atomic_replace(
    const std::filesystem::path& temporary,
    const std::filesystem::path& target) {
#if defined(_WIN32)
    return ::MoveFileExW(
        temporary.c_str(),
        target.c_str(),
        MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) != 0;
#else
    return std::rename(temporary.c_str(), target.c_str()) == 0;
#endif
}

void remove_regular_file(const std::filesystem::path& path) {
    std::error_code error;
    if (std::filesystem::is_regular_file(path, error) && !error) {
        std::filesystem::remove(path, error);
    }
}

UserDictionary::AtomicReplace make_atomic_replace(
    UserDictionary::AtomicReplace replacement) {
    if (replacement) {
        return replacement;
    }

    return [](const std::string& temporary, const std::string& target) {
        return atomic_replace(
            std::filesystem::path(temporary),
            std::filesystem::path(target));
    };
}

} // namespace

UserDictionary::UserDictionary(Clock clock)
    : clock_(make_clock(std::move(clock))),
      atomic_replace_(make_atomic_replace({})) {}

UserDictionary::UserDictionary(
    std::string path,
    Clock clock,
    AtomicReplace replacement)
    : clock_(make_clock(std::move(clock))),
      atomic_replace_(make_atomic_replace(std::move(replacement))),
      storage_path_(std::move(path)) {
    (void)load();
}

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
    std::unordered_map<std::string, UserEntry> loaded_entries;

    if (storage_path_.empty()) {
        entries_.clear();
        last_load_succeeded_ = true;
        return true;
    }

    const std::filesystem::path path(storage_path_);
    std::error_code error;
    const bool exists = std::filesystem::exists(path, error);
    if (error) {
        last_load_succeeded_ = false;
        return false;
    }
    if (!exists) {
        entries_.clear();
        last_load_succeeded_ = true;
        return true;
    }

    std::ifstream input(path, std::ios::binary);
    if (!input.is_open()) {
        last_load_succeeded_ = false;
        return false;
    }

    std::string line;
    while (std::getline(input, line)) {
        if (!line.empty() && line.back() == '\r') {
            line.pop_back();
        }

        UserEntry entry;
        if (parse_persistence_line(line, entry)) {
            loaded_entries[entry.word] = std::move(entry);
        }
    }

    if (input.bad()) {
        last_load_succeeded_ = false;
        return false;
    }

    entries_.swap(loaded_entries);
    last_load_succeeded_ = true;
    return true;
}

bool UserDictionary::save() const {
    if (storage_path_.empty() || !last_load_succeeded_) {
        return false;
    }

    const std::filesystem::path target(storage_path_);
    std::filesystem::path temporary = target;
    temporary += ".tmp";

    std::ofstream output(temporary, std::ios::binary | std::ios::trunc);
    if (!output.is_open()) {
        return false;
    }

    std::vector<const UserEntry*> ordered_entries;
    ordered_entries.reserve(entries_.size());
    for (const auto& item : entries_) {
        ordered_entries.push_back(&item.second);
    }
    std::sort(ordered_entries.begin(), ordered_entries.end(),
        [](const UserEntry* lhs, const UserEntry* rhs) {
            return lhs->word < rhs->word;
        });

    for (const UserEntry* entry : ordered_entries) {
        output << entry->word << '\t'
               << entry->pinyin << '\t'
               << entry->usage_count << '\t'
               << entry->last_used_timestamp << '\n';
        if (!output.good()) {
            output.close();
            remove_regular_file(temporary);
            return false;
        }
    }

    output.flush();
    const bool flushed = output.good();
    output.close();
    if (!flushed || output.fail()) {
        remove_regular_file(temporary);
        return false;
    }

    if (!atomic_replace_(temporary.string(), target.string())) {
        remove_regular_file(temporary);
        return false;
    }

    return true;
}

} // namespace nian::input::userdict
