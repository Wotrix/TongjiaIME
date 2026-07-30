// nian-ime-core/src/input/userdict/file_storage.cpp
// TSV-backed user dictionary storage implementation

#include "input/userdict/file_storage.h"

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
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <string_view>
#include <system_error>
#include <unordered_map>
#include <utility>

namespace nian::input::userdict {
namespace {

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
        !is_persistable_field(fields[0]) || !is_persistable_field(fields[1])) {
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

FileStorage::AtomicReplace make_atomic_replace(FileStorage::AtomicReplace replacement) {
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

FileStorage::FileStorage(std::string path, AtomicReplace atomic_replace)
    : path_(std::move(path)),
      atomic_replace_(make_atomic_replace(std::move(atomic_replace))) {}

bool FileStorage::Load(std::vector<UserEntry>& entries) {
    std::vector<UserEntry> loaded_entries;
    const std::filesystem::path path(path_);
    std::error_code error;
    const bool exists = std::filesystem::exists(path, error);
    if (error) {
        return false;
    }
    if (!exists) {
        entries.clear();
        return true;
    }

    std::ifstream input(path, std::ios::binary);
    if (!input.is_open()) {
        return false;
    }

    std::unordered_map<std::string, size_t> entry_indexes;
    std::string line;
    while (std::getline(input, line)) {
        if (!line.empty() && line.back() == '\r') {
            line.pop_back();
        }

        UserEntry entry;
        if (!parse_persistence_line(line, entry)) {
            continue;
        }

        const auto [iterator, inserted] = entry_indexes.emplace(entry.word, loaded_entries.size());
        if (inserted) {
            loaded_entries.push_back(std::move(entry));
        } else {
            loaded_entries[iterator->second] = std::move(entry);
        }
    }

    if (input.bad()) {
        return false;
    }

    entries = std::move(loaded_entries);
    return true;
}

bool FileStorage::Save(const std::vector<UserEntry>& entries) {
    if (path_.empty()) {
        return false;
    }

    for (const UserEntry& entry : entries) {
        if (!is_persistable_field(entry.word) || !is_persistable_field(entry.pinyin) ||
            entry.usage_count == 0) {
            return false;
        }
    }

    const std::filesystem::path target(path_);
    std::filesystem::path temporary = target;
    temporary += ".tmp";

    std::ofstream output(temporary, std::ios::binary | std::ios::trunc);
    if (!output.is_open()) {
        return false;
    }

    std::vector<const UserEntry*> ordered_entries;
    ordered_entries.reserve(entries.size());
    for (const UserEntry& entry : entries) {
        ordered_entries.push_back(&entry);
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
