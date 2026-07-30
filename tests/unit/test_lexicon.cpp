// nian-ime-core/tests/unit/test_lexicon.cpp
// Unit tests for the lexicon module

#include "input/lexicon/word_entry.h"
#include "input/lexicon/trie.h"
#include "input/lexicon/dictionary.h"
#include "input/lexicon/loader.h"
#include "input/decoder/decoder.h"
#include "engine/nian_dict.h"
#include <cstdio>
#include <cassert>
#include <string>

using namespace nian::input::lexicon;
using namespace nian::input::decoder;
using namespace nian::engine;

namespace {

constexpr const char* kExpectedCoreDictPath = "data/seed.dict";

LoadResult load_core_dict() {
    const std::string actual_path = std::string(NIAN_TEST_DATA_DIR) + "/seed.dict";
    auto result = load_text_dict(actual_path);

    if (result.entries.empty()) {
        std::fprintf(stderr, "[ ERROR ] Dictionary loading failed\n");
        std::fprintf(stderr, "  expected path: %s\n", kExpectedCoreDictPath);
        std::fprintf(stderr, "  actual path:   %s\n", actual_path.c_str());
        if (result.errors.empty()) {
            std::fprintf(stderr, "  reason:        no valid entries were loaded\n");
        } else {
            for (const auto& error : result.errors) {
                std::fprintf(stderr, "  reason:        %s\n", error.c_str());
            }
        }
    }

    return result;
}

} // namespace

void test_word_entry_create() {
    std::vector<std::string> py = {"ni", "hao"};
    WordEntry entry("你好", py, 100000);
    assert(entry.word == "你好");
    assert(entry.pinyin_list.size() == 2);
    assert(entry.pinyin_list[0] == "ni");
    assert(entry.pinyin_list[1] == "hao");
    assert(entry.frequency == 100000);
    assert(entry.user_frequency == 0);
    assert(entry.flags == 0);
    printf("[  OK  ] word_entry_create\n");
}

void test_word_entry_full_pinyin() {
    WordEntry entry("中国", {"zhong", "guo"}, 90000);
    assert(entry.full_pinyin() == "zhongguo");
    printf("[  OK  ] word_entry_full_pinyin\n");
}

void test_word_entry_equality() {
    WordEntry a("你好", {"ni", "hao"}, 100);
    WordEntry b("你好", {"ni", "hao"}, 100);
    WordEntry c("你好", {"ni", "hao"}, 200);
    assert(a == b);
    printf("[  OK  ] word_entry_equality\n");
}

void test_lex_trie_insert_exact() {
    LexTrie trie;
    trie.insert(WordEntry("你好", {"ni", "hao"}, 100000));
    assert(trie.entry_count() == 1);
    auto results = trie.search_exact("nihao");
    assert(results.size() == 1);
    assert(results[0].word == "你好");
    assert(results[0].frequency == 100000);
    printf("[  OK  ] lex_trie_insert_exact\n");
}

void test_lex_trie_search_no_match() {
    LexTrie trie;
    trie.insert(WordEntry("你好", {"ni", "hao"}, 100000));
    auto results = trie.search_exact("hello");
    assert(results.empty());
    printf("[  OK  ] lex_trie_search_no_match\n");
}

void test_lex_trie_prefix_search() {
    LexTrie trie;
    trie.insert(WordEntry("你好", {"ni", "hao"}, 100000));
    trie.insert(WordEntry("你", {"ni"}, 10000));
    trie.insert(WordEntry("您好", {"nin", "hao"}, 9000));
    auto results = trie.search_prefix("ni", 10);
    assert(results.size() >= 2);
    printf("[  OK  ] lex_trie_prefix_search: %zu\n", results.size());
}

void test_lex_trie_multiple_entries_same_key() {
    LexTrie trie;
    trie.insert(WordEntry("你好", {"ni", "hao"}, 100000));
    trie.insert(WordEntry("尼浩", {"ni", "hao"}, 50));
    trie.insert(WordEntry("泥蒿", {"ni", "hao"}, 30));
    auto results = trie.search_exact("nihao");
    assert(results.size() == 3);
    assert(results[0].frequency == 100000);
    printf("[  OK  ] lex_trie_multiple_entries_same_key\n");
}

void test_lex_trie_entry_count() {
    LexTrie trie;
    assert(trie.entry_count() == 0);
    trie.insert(WordEntry("你好", {"ni", "hao"}, 100));
    trie.insert(WordEntry("中国", {"zhong", "guo"}, 200));
    trie.insert(WordEntry("你", {"ni"}, 300));
    assert(trie.entry_count() == 3);
    printf("[  OK  ] lex_trie_entry_count\n");
}

void test_loader_basic() {
    auto result = load_core_dict();
    assert(!result.entries.empty());
    assert(result.lines_skipped == 0);
    assert(result.entries[0].word == "你好");
    assert(result.entries[0].pinyin_list.size() == 2);
    assert(result.entries[0].frequency == 100000);
    printf("[  OK  ] loader_basic: %zu entries\n", result.entries.size());
}

void test_loader_nihao_exists() {
    auto result = load_core_dict();
    bool found = false;
    for (const auto& e : result.entries) {
        if (e.word == "你好" && e.frequency == 100000) { found = true; break; }
    }
    assert(found);
    printf("[  OK  ] loader_nihao_exists\n");
}

void test_loader_zhongguo_exists() {
    auto result = load_core_dict();
    bool found = false;
    for (const auto& e : result.entries) {
        if (e.word == "中国" && e.full_pinyin() == "zhongguo") { found = true; break; }
    }
    assert(found);
    printf("[  OK  ] loader_zhongguo_exists\n");
}

void test_lexicon_dict_search_exact() {
    LexiconDict dict;
    dict.trie().insert(WordEntry("你好", {"ni", "hao"}, 100000));
    dict.trie().insert(WordEntry("中国", {"zhong", "guo"}, 90000));
    dict.open("");
    auto r = dict.search_exact("nihao");
    assert(!r.entries.empty());
    assert(r.entries[0].word == "你好");
    r = dict.search_exact("zhongguo");
    assert(!r.entries.empty());
    assert(r.entries[0].word == "中国");
    printf("[  OK  ] lexicon_dict_search_exact\n");
}

void test_lexicon_dict_search_prefix() {
    LexiconDict dict;
    dict.trie().insert(WordEntry("你好", {"ni", "hao"}, 100000));
    dict.trie().insert(WordEntry("你", {"ni"}, 10000));
    dict.trie().insert(WordEntry("您好", {"nin", "hao"}, 9000));
    dict.open("");
    auto r = dict.search_prefix("ni", 10);
    assert(!r.entries.empty());
    printf("[  OK  ] lexicon_dict_search_prefix: %zu\n", r.entries.size());
}

void test_lexicon_dict_from_loader() {
    auto lr = load_core_dict();
    assert(!lr.entries.empty());
    LexiconDict dict;
    for (const auto& e : lr.entries) dict.trie().insert(e);
    dict.open("");
    auto r = dict.search_exact("nihao");
    assert(!r.entries.empty());
    bool found = false;
    for (const auto& e : r.entries) {
        if (e.word == "你好") { found = true; break; }
    }
    assert(found);
    printf("[  OK  ] lexicon_dict_from_loader: %zu entries\n", dict.trie().entry_count());
}

void test_lexicon_dict_open_loads_text_file() {
    nian::input::lexicon::LexiconDict dict;
    assert(dict.open(std::string(NIAN_TEST_DATA_DIR) + "/seed.dict"));
    const auto result = dict.search_exact("nihao");
    assert(!result.entries.empty());
    assert(result.entries.front().word == "你好");
    std::printf("[  OK  ] lexicon_dict_open_loads_text_file\n");
}

void test_decoder_with_lexicon_nihao() {
    auto lr = load_core_dict();
    LexiconDict dict;
    for (const auto& e : lr.entries) dict.trie().insert(e);
    dict.open("");
    NianDecoder decoder(dict);
    auto result = decoder.decode("nihao");
    assert(!result.sentence.empty());
    assert(result.sentence == "你好");
    printf("[  OK  ] decoder_with_lexicon_nihao: %s\n", result.sentence.c_str());
}

void test_decoder_with_lexicon_zhongguo() {
    auto lr = load_core_dict();
    LexiconDict dict;
    for (const auto& e : lr.entries) dict.trie().insert(e);
    dict.open("");
    NianDecoder decoder(dict);
    auto result = decoder.decode("zhongguo");
    assert(!result.sentence.empty());
    assert(result.sentence == "中国");
    printf("[  OK  ] decoder_with_lexicon_zhongguo: %s\n", result.sentence.c_str());
}

void test_decoder_with_lexicon_women() {
    auto lr = load_core_dict();
    LexiconDict dict;
    for (const auto& e : lr.entries) dict.trie().insert(e);
    dict.open("");
    NianDecoder decoder(dict);
    auto result = decoder.decode("women");
    assert(!result.sentence.empty());
    assert(result.sentence == "我们");
    printf("[  OK  ] decoder_with_lexicon_women: %s\n", result.sentence.c_str());
}

void test_decoder_with_lexicon_multi_path() {
    auto lr = load_core_dict();
    LexiconDict dict;
    for (const auto& e : lr.entries) dict.trie().insert(e);
    dict.open("");
    NianDecoder decoder(dict);
    auto result = decoder.decode("nihao", 3);
    assert(!result.paths.empty());
    printf("[  OK  ] decoder_with_lexicon_multi_path: %zu paths, best: %s\n",
           result.paths.size(), result.sentence.c_str());
}

void test_decoder_with_lexicon_ninhao() {
    auto lr = load_core_dict();
    LexiconDict dict;
    for (const auto& e : lr.entries) dict.trie().insert(e);
    dict.open("");
    NianDecoder decoder(dict);
    auto result = decoder.decode("ninhao");
    assert(!result.sentence.empty());
    printf("[  OK  ] decoder_with_lexicon_ninhao: %s\n", result.sentence.c_str());
}
