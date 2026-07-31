// NianIME nine-key (T9) dictionary lookup tests

#include "input/lexicon/dictionary.h"
#include "input/lexicon/word_entry.h"
#include "engine/nian_dict.h"

#include <cassert>
#include <cstdio>
#include <string>

using nian::input::lexicon::LexiconDict;
using nian::input::lexicon::WordEntry;
using nian::engine::DictEntry;

static LexiconDict build_test_dict() {
    LexiconDict dict;
    dict.trie().insert(WordEntry("你好", {"ni", "hao"}, 1000));
    dict.trie().insert(WordEntry("尼浩", {"ni", "hao"}, 50));
    dict.trie().insert(WordEntry("你好吗", {"ni", "hao", "ma"}, 500));
    dict.trie().insert(WordEntry("中国", {"zhong", "guo"}, 900));
    dict.trie().insert(WordEntry("工作", {"gong", "zuo"}, 800));
    dict.trie().insert(WordEntry("学习", {"xue", "xi"}, 700));
    dict.open("");
    return dict;
}

void test_ninekey_nihao() {
    auto dict = build_test_dict();
    auto result = dict.search_ninekey("64426", 10);
    assert(!result.entries.empty());
    assert(result.entries[0].word == "你好");
    printf("[  OK  ] ninekey_nihao: %s (freq=%u)\n",
           result.entries[0].word.c_str(), result.entries[0].frequency);
}

void test_ninekey_invalid_digits() {
    auto dict = build_test_dict();
    auto result = dict.search_ninekey("644a6", 10);
    assert(result.entries.empty());
    printf("[  OK  ] ninekey_invalid_digits\n");
}

void test_ninekey_empty_input() {
    auto dict = build_test_dict();
    auto result = dict.search_ninekey("", 10);
    assert(result.entries.empty());
    printf("[  OK  ] ninekey_empty_input\n");
}

void test_ninekey_no_match() {
    auto dict = build_test_dict();
    auto result = dict.search_ninekey("99999", 10);
    assert(result.entries.empty());
    printf("[  OK  ] ninekey_no_match\n");
}

void test_ninekey_limit() {
    auto dict = build_test_dict();
    // "64426" -> nihao -> [你好, 尼浩] at minimum
    auto result = dict.search_ninekey("64426", 1);
    assert(result.entries.size() == 1);
    assert(result.entries[0].word == "你好");
    printf("[  OK  ] ninekey_limit: %zu entries, first=%s\n",
           result.entries.size(), result.entries[0].word.c_str());
}

void test_ninekey_zhongguo() {
    auto dict = build_test_dict();
    auto result = dict.search_ninekey("94664486", 10);
    assert(!result.entries.empty());
    assert(result.entries[0].word == "中国");
    printf("[  OK  ] ninekey_zhongguo: %s\n", result.entries[0].word.c_str());
}
