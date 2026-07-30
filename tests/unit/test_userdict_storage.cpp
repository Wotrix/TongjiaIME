// nian-ime-core/tests/unit/test_userdict_storage.cpp
// User dictionary storage abstraction tests

#include "input/ranker/ranker.h"
#include "input/userdict/file_storage.h"
#include "input/userdict/memory_storage.h"
#include "input/userdict/user_dictionary.h"

#include <cassert>
#include <cstdint>
#include <cstdio>
#include <filesystem>
#include <memory>
#include <string>
#include <type_traits>
#include <vector>

using nian::input::ranker::Candidate;
using nian::input::ranker::CandidateRanker;
using nian::input::userdict::FileStorage;
using nian::input::userdict::MemoryStorage;
using nian::input::userdict::UserDictionary;
using nian::input::userdict::UserEntry;

namespace {

std::filesystem::path storage_test_path(const char* filename) {
    const std::filesystem::path directory =
        std::filesystem::path(NIAN_TEST_TEMP_DIR) / "userdict_storage";
    std::error_code error;
    std::filesystem::create_directories(directory, error);
    assert(!error);

    const std::filesystem::path path = directory / filename;
    std::filesystem::remove(path, error);
    assert(!error);
    std::filesystem::remove(std::filesystem::path(path.string() + ".tmp"), error);
    assert(!error);
    return path;
}

} // namespace

void test_memory_storage_save_load_snapshot() {
    MemoryStorage storage;
    std::vector<UserEntry> saved = {
        {"年", "nian", 7, 101},
        {"NianIME", "nian ime", 2, 202},
    };

    assert(storage.Save(saved));
    saved.clear();

    std::vector<UserEntry> loaded;
    assert(storage.Load(loaded));
    assert(loaded.size() == 2);
    assert(loaded[0].word == "年");
    assert(loaded[0].pinyin == "nian");
    assert(loaded[0].usage_count == 7);
    assert(loaded[0].last_used_timestamp == 101);
    assert(loaded[1].word == "NianIME");
    assert(loaded[1].pinyin == "nian ime");
    assert(loaded[1].usage_count == 2);
    assert(loaded[1].last_used_timestamp == 202);

    loaded[0].word = "mutated";
    std::vector<UserEntry> reloaded;
    assert(storage.Load(reloaded));
    assert(reloaded[0].word == "年");
    std::printf("[  OK  ] memory_storage_save_load_snapshot\n");
}

void test_memory_storage_user_dictionary_learn_load_save() {
    auto storage = std::make_shared<MemoryStorage>();
    uint64_t now = 100;
    UserDictionary dictionary(storage, [&now]() { return ++now; });

    dictionary.learn("NianIME", "nian ime");
    dictionary.learn("NianIME", "nian ime");
    assert(dictionary.save());

    UserDictionary restored(storage);
    assert(restored.get_frequency("NianIME") == 2);
    const auto entry = restored.get_entry("NianIME");
    assert(entry.has_value());
    assert(entry->pinyin == "nian ime");
    assert(entry->last_used_timestamp == 102);
    std::printf("[  OK  ] memory_storage_user_dictionary_learn_load_save\n");
}

void test_file_storage_persistence_restore() {
    const auto path = storage_test_path("restore.tsv");
    FileStorage storage(path.string());
    const std::vector<UserEntry> saved = {
        {"NianIME", "nian ime", 10, 1000},
        {"年", "nian", 3, 2000},
    };

    assert(storage.Save(saved));
    assert(std::filesystem::exists(path));

    FileStorage restored_storage(path.string());
    std::vector<UserEntry> restored;
    assert(restored_storage.Load(restored));
    assert(restored.size() == 2);
    assert(restored[0].word == "NianIME");
    assert(restored[0].pinyin == "nian ime");
    assert(restored[0].usage_count == 10);
    assert(restored[0].last_used_timestamp == 1000);
    assert(restored[1].word == "年");
    assert(restored[1].pinyin == "nian");
    assert(restored[1].usage_count == 3);
    assert(restored[1].last_used_timestamp == 2000);
    std::printf("[  OK  ] file_storage_persistence_restore\n");
}

void test_userdict_storage_constructor_api_and_ranker_restore() {
    static_assert(std::is_constructible_v<UserDictionary, std::string>);

    auto storage = std::make_shared<MemoryStorage>();
    assert(storage->Save({{"preferred", "preferred", 2, 42}}));
    UserDictionary dictionary(storage);

    CandidateRanker ranker(&dictionary);
    const std::vector<Candidate> candidates = {
        Candidate{"original-first", "same", 50},
        Candidate{"preferred", "same", 50},
    };
    const auto ranked = ranker.rank(candidates);
    assert(ranked.front().word == "preferred");
    assert(ranked.front().user_frequency == 2);
    std::printf("[  OK  ] userdict_storage_constructor_api_and_ranker_restore\n");
}
