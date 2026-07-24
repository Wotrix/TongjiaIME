// nian-ime-core/tests/unit/test_userdict_persistence.cpp
// User dictionary persistence tests

#include "input/userdict/user_dictionary.h"

#include <cassert>
#include <cstdint>
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <iterator>
#include <string>

using nian::input::userdict::UserDictionary;

namespace {

std::filesystem::path persistence_test_path(const char* filename) {
    const std::filesystem::path root =
        std::filesystem::path(NIAN_TEST_TEMP_DIR) / "userdict_persistence";
    std::error_code error;
    std::filesystem::create_directories(root, error);
    assert(!error);

    const std::filesystem::path path = root / filename;
    std::filesystem::remove(path, error);
    error.clear();
    std::filesystem::remove(std::filesystem::path(path.string() + ".tmp"), error);
    return path;
}

void write_text(const std::filesystem::path& path, const std::string& text) {
    std::ofstream output(path, std::ios::binary | std::ios::trunc);
    assert(output.is_open());
    output << text;
    output.close();
    assert(!output.fail());
}

std::string read_text(const std::filesystem::path& path) {
    std::ifstream input(path, std::ios::binary);
    assert(input.is_open());
    return std::string(
        std::istreambuf_iterator<char>(input),
        std::istreambuf_iterator<char>());
}

} // namespace

void test_userdict_constructor_auto_load() {
    const auto path = persistence_test_path("auto_load.txt");
    write_text(path, "NianIME\tnian ime\t10\t1720000000\n");

    UserDictionary dictionary(path.string());

    assert(dictionary.get_frequency("NianIME") == 10);
    const auto entry = dictionary.get_entry("NianIME");
    assert(entry.has_value());
    assert(entry->pinyin == "nian ime");
    assert(entry->last_used_timestamp == 1720000000);
    std::printf("[  OK  ] userdict_constructor_auto_load\n");
}

void test_userdict_missing_file_success() {
    const auto path = persistence_test_path("missing.txt");

    UserDictionary dictionary(path.string());

    assert(dictionary.get_frequency("missing") == 0);
    assert(dictionary.load());
    std::printf("[  OK  ] userdict_missing_file_success\n");
}

void test_userdict_empty_file_success() {
    const auto path = persistence_test_path("empty.txt");
    write_text(path, "");

    UserDictionary dictionary(path.string());

    assert(dictionary.get_frequency("empty") == 0);
    assert(dictionary.load());
    std::printf("[  OK  ] userdict_empty_file_success\n");
}

void test_userdict_corrupted_lines_are_skipped() {
    const auto path = persistence_test_path("corrupted.txt");
    write_text(path,
        "valid\tvalid pinyin\t3\t100\n"
        "not-enough-columns\n"
        "bad-count\tbad\tnot-a-number\t100\n"
        "zero-count\tzero\t0\t100\n"
        "overflow\toverflow\t4294967296\t100\n"
        "timestamp-overflow\toverflow\t1\t18446744073709551616\n"
        "too-many\tcolumns\t5\t100\textra\n"
        "crlf\tvalid crlf\t5\t300\r\n"
        "duplicate\tfirst\t1\t10\n"
        "duplicate\tsecond\t7\t20\n"
        "valid-two\tvalid two\t4\t200\n");

    UserDictionary dictionary(path.string());

    assert(dictionary.get_frequency("valid") == 3);
    assert(dictionary.get_frequency("valid-two") == 4);
    assert(dictionary.get_frequency("not-enough-columns") == 0);
    assert(dictionary.get_frequency("bad-count") == 0);
    assert(dictionary.get_frequency("zero-count") == 0);
    assert(dictionary.get_frequency("overflow") == 0);
    assert(dictionary.get_frequency("timestamp-overflow") == 0);
    assert(dictionary.get_frequency("too-many") == 0);
    assert(dictionary.get_frequency("crlf") == 5);
    assert(dictionary.get_frequency("duplicate") == 7);
    const auto duplicate = dictionary.get_entry("duplicate");
    assert(duplicate.has_value());
    assert(duplicate->pinyin == "second");
    std::printf("[  OK  ] userdict_corrupted_lines_are_skipped\n");
}

void test_userdict_save_and_reload() {
    const auto path = persistence_test_path("save_reload.txt");
    uint64_t now = 1720000000;
    UserDictionary dictionary(path.string(), [&now]() { return now; });

    for (uint32_t count = 0; count < 10; ++count) {
        ++now;
        dictionary.learn("NianIME", "nian ime");
    }
    for (uint32_t count = 0; count < 3; ++count) {
        ++now;
        dictionary.learn("年", "nian");
    }

    assert(dictionary.save());
    assert(std::filesystem::exists(path));
    assert(!std::filesystem::exists(std::filesystem::path(path.string() + ".tmp")));

    UserDictionary reloaded(path.string());
    assert(reloaded.get_frequency("NianIME") == 10);
    assert(reloaded.get_frequency("年") == 3);
    const auto entry = reloaded.get_entry("NianIME");
    assert(entry.has_value());
    assert(entry->pinyin == "nian ime");
    assert(entry->last_used_timestamp == 1720000010);
    std::printf("[  OK  ] userdict_save_and_reload\n");
}

void test_userdict_atomic_save_preserves_existing_file() {
    const auto path = persistence_test_path("atomic_preserve.txt");
    uint64_t now = 100;
    UserDictionary dictionary(path.string(), [&now]() { return now; });

    dictionary.learn("stable", "stable");
    dictionary.learn("stable", "stable");
    assert(dictionary.save());
    const std::string original_bytes = read_text(path);

    const std::filesystem::path temporary(path.string() + ".tmp");
    bool replacement_called = false;
    std::string replacement_input;
    UserDictionary failing_dictionary(
        path.string(),
        [&now]() { return now; },
        [&](const std::string& temporary_path, const std::string& target_path) {
            replacement_called = true;
            assert(target_path == path.string());
            assert(std::filesystem::exists(temporary_path));
            replacement_input = read_text(temporary_path);
            return false;
        });
    assert(failing_dictionary.last_load_succeeded());
    failing_dictionary.learn("stable", "stable");
    assert(!failing_dictionary.save());
    assert(replacement_called);
    assert(replacement_input == "stable\tstable\t3\t100\n");
    assert(read_text(path) == original_bytes);
    assert(!std::filesystem::exists(temporary));

    UserDictionary reloaded(path.string());
    assert(reloaded.get_frequency("stable") == 2);
    std::printf("[  OK  ] userdict_atomic_save_preserves_existing_file\n");
}

void test_userdict_rejects_unserializable_fields() {
    const auto path = persistence_test_path("invalid_fields.txt");
    UserDictionary dictionary(path.string());

    dictionary.learn("bad\tword", "pinyin");
    dictionary.learn("bad\nword", "pinyin");
    dictionary.learn("bad\rword", "pinyin");
    dictionary.learn("word-tab", "bad\tpinyin");
    dictionary.learn("word-newline", "bad\npinyin");
    dictionary.learn("valid", "valid pinyin");

    assert(dictionary.get_frequency("bad\tword") == 0);
    assert(dictionary.get_frequency("word-tab") == 0);
    assert(dictionary.save());

    UserDictionary reloaded(path.string());
    assert(reloaded.get_frequency("valid") == 1);
    assert(reloaded.get_frequency("bad\nword") == 0);
    assert(reloaded.get_frequency("word-newline") == 0);
    std::printf("[  OK  ] userdict_rejects_unserializable_fields\n");
}

void test_userdict_load_failure_is_observable_and_preserves_memory() {
    const auto path = persistence_test_path("load_failure.txt");
    write_text(path, "stable\tstable\t2\t100\n");

    UserDictionary dictionary(path.string());
    assert(dictionary.last_load_succeeded());
    assert(dictionary.get_frequency("stable") == 2);

    std::error_code error;
    std::filesystem::remove(path, error);
    assert(!error);
    std::filesystem::create_directory(path, error);
    assert(!error);

    assert(!dictionary.load());
    assert(!dictionary.last_load_succeeded());
    assert(dictionary.get_frequency("stable") == 2);
    assert(!dictionary.save());

    UserDictionary failed_constructor(path.string());
    assert(!failed_constructor.last_load_succeeded());

    std::filesystem::remove(path, error);
    assert(!error);
    std::printf("[  OK  ] userdict_load_failure_is_observable_and_preserves_memory\n");
}
