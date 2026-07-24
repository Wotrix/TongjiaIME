// nian-ime-core/tests/unit/test_ranker.cpp
// Candidate ranker unit and integration tests

#include "input/ranker/ranker.h"
#include "input/decoder/decoder.h"
#include "input/lexicon/dictionary.h"
#include "input/lexicon/word_entry.h"

#include <cassert>
#include <cmath>
#include <cstdio>
#include <vector>

using nian::input::ranker::Candidate;
using nian::input::ranker::CandidateRanker;
using nian::input::decoder::NianDecoder;
using nian::input::lexicon::LexiconDict;
using nian::input::lexicon::WordEntry;

void test_ranker_frequency_ordering() {
    CandidateRanker ranker;
    const auto ranked = ranker.rank({
        Candidate{"B", "b", 10},
        Candidate{"A", "a", 100},
    });

    assert(ranked.size() == 2);
    assert(ranked.front().word == "A");
    assert(ranked.front().score > ranked.back().score);
    std::printf("[  OK  ] ranker_frequency_ordering\n");
}

void test_ranker_complete_word_preference() {
    const double one_step_score = std::log(101.0);
    CandidateRanker ranker;
    const auto ranked = ranker.rank({
        Candidate{"人工智能", "ren'gong'zhi'neng", 100, one_step_score * 2.0, 2},
        Candidate{"人工智能", "rengongzhineng", 100, one_step_score, 1},
    });

    assert(ranked.size() == 2);
    assert(ranked.front().segment_count == 1);
    std::printf("[  OK  ] ranker_complete_word_preference\n");
}

void test_ranker_stable_sorting() {
    CandidateRanker ranker;
    const auto ranked = ranker.rank({
        Candidate{"first", "same", 100},
        Candidate{"second", "same", 100},
    });

    assert(ranked.size() == 2);
    assert(ranked[0].word == "first");
    assert(ranked[1].word == "second");
    std::printf("[  OK  ] ranker_stable_sorting\n");
}

void test_ranker_decoder_integration_zhongguo() {
    LexiconDict dict;
    dict.trie().insert(WordEntry("中国", {"zhong", "guo"}, 90000));
    dict.open("");

    NianDecoder decoder(dict);
    const auto result = decoder.decode("zhongguo", 5);

    assert(!result.paths.empty());
    assert(result.sentence == "中国");
    assert(result.paths.front().sentence() == "中国");
    std::printf("[  OK  ] ranker_decoder_integration_zhongguo\n");
}

void test_ranker_decoder_integration_complete_word() {
    LexiconDict dict;
    dict.trie().insert(WordEntry("人工智能", {"ren", "gong", "zhi", "neng"}, 100));
    dict.trie().insert(WordEntry("人工", {"ren", "gong"}, 100));
    dict.trie().insert(WordEntry("智能", {"zhi", "neng"}, 100));
    dict.open("");

    NianDecoder decoder(dict);
    const auto result = decoder.decode("rengongzhineng", 1);

    assert(result.paths.size() == 1);
    assert(result.sentence == "人工智能");
    assert(result.segmentation == "rengongzhineng");
    assert(result.paths.front().sentence() == "人工智能");
    assert(result.paths.front().steps.size() == 1);
    std::printf("[  OK  ] ranker_decoder_integration_complete_word\n");
}
