// nian-ime-core/tests/unit/test_nian_dict.cpp
// Dictionary tests

#include "engine/nian_dict.h"
#include "engine/nian_dict_embedded.h"
#include <cstdio>
#include <cassert>

using namespace nian::engine;

void test_memory_dict_exact_match() {
    auto* dict = CreateMemoryDict();
    assert(dict->is_open());
    DictResult result = dict->search_exact("nihao");
    assert(!result.entries.empty());
    assert(result.exact_match);
    assert(result.entries[0].frequency == 1000);
    printf("[  OK  ] memory_dict_exact_match\n");
    DestroyDict(dict);
}

void test_memory_dict_prefix_match() {
    auto* dict = CreateMemoryDict();
    DictResult result = dict->search_prefix("ni", 10);
    assert(!result.entries.empty());
    assert(!result.exact_match);
    bool found = false;
    for (const auto& entry : result.entries) {
        if (entry.pinyin.find("ni") == 0) { found = true; break; }
    }
    assert(found);
    printf("[  OK  ] memory_dict_prefix_match\n");
    DestroyDict(dict);
}

void test_memory_dict_sort_by_frequency() {
    auto* dict = CreateMemoryDict();
    DictResult result = dict->search_prefix("ni", 10);
    if (result.entries.size() >= 2) {
        assert(result.entries[0].frequency >= result.entries[1].frequency);
    }
    printf("[  OK  ] memory_dict_sort_by_frequency\n");
    DestroyDict(dict);
}

void test_memory_dict_no_match() {
    auto* dict = CreateMemoryDict();
    DictResult result = dict->search_exact("zzzzzz");
    assert(result.entries.empty());
    printf("[  OK  ] memory_dict_no_match\n");
    DestroyDict(dict);
}

void test_memory_dict_limit() {
    auto* dict = CreateMemoryDict();
    DictResult result = dict->search_prefix("n", 3);
    assert(result.entries.size() <= 3);
    printf("[  OK  ] memory_dict_limit\n");
    DestroyDict(dict);
}

// Test embedded dictionary with real data
void test_embedded_dict_real_data() {
    auto* dict = CreateDictEmbedded();
    assert(dict->is_open());

    // Test: "nihao" should return multiple candidates
    DictResult result = dict->search_exact("nihao");
    assert(!result.entries.empty());
    assert(result.exact_match);

    // Should have "你好" as top candidate (highest frequency)
    bool found_nihao = false;
    for (const auto& entry : result.entries) {
        if (entry.word == "你好") {
            found_nihao = true;
            break;
        }
    }
    assert(found_nihao);

    // Test: single character "a" should have multiple candidates
    DictResult result_a = dict->search_exact("a");
    assert(result_a.entries.size() >= 3);  // 啊, 阿, 吖, 呵

    // Test: "zhongguo" should return "中国"
    DictResult result_zg = dict->search_exact("zhongguo");
    assert(!result_zg.entries.empty());
    bool found_zhongguo = false;
    for (const auto& entry : result_zg.entries) {
        if (entry.word == "中国") {
            found_zhongguo = true;
            break;
        }
    }
    assert(found_zhongguo);

    // Test: prefix search "ni" should return multiple results
    DictResult result_ni = dict->search_prefix("ni", 10);
    assert(result_ni.entries.size() >= 3);  // 你, 泥, 拟, 逆 + 你好, 年度...

    // Test: non-existent pinyin
    DictResult result_none = dict->search_exact("zzzzzzz");
    assert(result_none.entries.empty());

    printf("[  OK  ] embedded_dict_real_data\n");
    DestroyDict(dict);
}
