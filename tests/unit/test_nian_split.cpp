// nian-ime-core/tests/unit/test_pinyin_segmenter.cpp
#include "engine/nian_split.h"
#include <cstdio>
#include <cassert>

using namespace nian::engine;

void test_segmenter_basic() {
    auto result = cut_min_segments("nihao", true);
    assert(result.size() == 2);
    assert(result[0] == "ni");
    assert(result[1] == "hao");
    printf("[  OK  ] segmenter_basic\n");
}

void test_segmenter_single_syllable() {
    auto result = cut_min_segments("ni", true);
    assert(result.size() == 1);
    assert(result[0] == "ni");
    printf("[  OK  ] segmenter_single_syllable\n");
}

void test_segmenter_longer_input() {
    auto result = cut_min_segments("zhongguo", true);
    assert(result.size() == 2);
    assert(result[0] == "zhong");
    assert(result[1] == "guo");
    printf("[  OK  ] segmenter_longer_input\n");
}

void test_segmenter_greedy_vs_dp() {
    auto greedy = cut_greedy("xian", true);
    auto dp = cut_min_segments("xian", true);
    assert(!dp.empty());
    assert(!greedy.empty());
    printf("[  OK  ] segmenter_greedy_vs_dp\n");
}

void test_segmenter_is_complete() {
    assert(is_complete_pinyin("nihao"));
    assert(is_complete_pinyin("ni"));
    assert(!is_complete_pinyin("nih"));
    assert(!is_complete_pinyin("xyz"));
    printf("[  OK  ] segmenter_is_complete\n");
}

void test_segmenter_multi_segment() {
    auto result = segment("ni'hao");
    assert(result.size() == 2);
    assert(result[0].size() == 1);
    assert(result[1].size() == 1);
    assert(result[0][0] == "ni");
    assert(result[1][0] == "hao");
    printf("[  OK  ] segmenter_multi_segment\n");
}

void test_intact_pinyin_set() {
    const auto& set = intact_pinyin_set();
    assert(set.find("ni") != set.end());
    assert(set.find("hao") != set.end());
    assert(set.find("zhong") != set.end());
    assert(set.find("nih") == set.end());
    printf("[  OK  ] intact_pinyin_set\n");
}

void test_intact_pinyin_count() {
    const auto& list = intact_pinyin_list();
    // 417 pinyin syllables (including biang, fiao, jve, lve, nve, qve, xve, yve, etc.)
    assert(list.size() == 417);
    printf("[  OK  ] intact_pinyin_count (417 syllables)\n");
}
