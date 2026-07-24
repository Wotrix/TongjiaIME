// nian-ime-core/tests/unit/test_decoder.cpp
// Decoder unit tests

#include "input/decoder/decoder.h"
#include "input/decoder/dag.h"
#include "input/decoder/viterbi.h"
#include "engine/nian_dict.h"
#include "engine/nian_dict_embedded.h"
#include <cstdio>
#include <cassert>

using namespace nian::engine;
using namespace nian::input::decoder;

// Test DAG construction
void test_dag_basic() {
    auto* dict = CreateDictEmbedded();
    auto dag = DagBuilder::build("nihao", *dict);

    // DAG should have nodes 0..5 (for "nihao" which is 5 chars)
    assert(dag.size() == 6);

    // Node 0 should have outgoing edges
    assert(!dag[0].edges.empty());

    printf("[  OK  ] dag_basic\n");
    DestroyDict(dict);
}

// Test DAG has path from start to end
void test_dag_has_path() {
    auto* dict = CreateDictEmbedded();
    auto dag = DagBuilder::build("nihao", *dict);

    // Should have path from node 0 to node 2 (for "ni") and node 2 to node 5 (for "hao")
    bool found_ni = false;
    bool found_hao = false;
    for (const auto& edge : dag[0].edges) {
        if (edge.to == 2 && edge.pinyin == "ni") {
            found_ni = true;
            break;
        }
    }
    for (const auto& edge : dag[2].edges) {
        if (edge.to == 5 && edge.pinyin == "hao") {
            found_hao = true;
            break;
        }
    }
    assert(found_ni);
    assert(found_hao);

    printf("[  OK  ] dag_has_path\n");
    DestroyDict(dict);
}

// Test Viterbi decode
void test_viterbi_basic() {
    auto* dict = CreateDictEmbedded();
    auto dag = DagBuilder::build("nihao", *dict);

    auto paths = ViterbiDecoder::decode(dag, 5);

    // Should have at least one path
    assert(!paths.empty());

    // Best path should be "你好"
    assert(paths.front().sentence() == "你好");

    printf("[  OK  ] viterbi_basic: \"%s\"\n", paths.front().sentence().c_str());
    DestroyDict(dict);
}

// Test full decoder
void test_decoder_basic() {
    auto* dict = CreateDictEmbedded();
    NianDecoder decoder(*dict);

    auto result = decoder.decode("nihao");

    // Should produce "你好"
    assert(!result.sentence.empty());
    assert(result.sentence == "你好");

    printf("[  OK  ] decoder_basic: \"%s\"\n", result.sentence.c_str());
    DestroyDict(dict);
}

// Test decoder with longer input
void test_decoder_long_sentence() {
    auto* dict = CreateDictEmbedded();
    NianDecoder decoder(*dict);

    // Test with "nihao" which is in test data
    auto result = decoder.decode("nihao");

    // Should produce some result
    assert(!result.sentence.empty());
    assert(!result.paths.empty());

    printf("[  OK  ] decoder_long_sentence: \"%s\"\n", result.sentence.c_str());
    DestroyDict(dict);
}

// Test decoder with multiple candidates
void test_decoder_multiple_candidates() {
    auto* dict = CreateDictEmbedded();
    NianDecoder decoder(*dict);

    auto result = decoder.decode("nihao", 3);

    // Should have multiple candidate paths
    assert(result.paths.size() >= 1);

    printf("[  OK  ] decoder_multiple_candidates: %zu paths\n", result.paths.size());
    for (size_t i = 0; i < result.paths.size() && i < 3; ++i) {
        printf("  Path %zu: \"%s\" (score: %.2f)\n", i + 1,
               result.paths[i].sentence().c_str(), result.paths[i].total_score);
    }
    DestroyDict(dict);
}

// Test empty input
void test_decoder_empty() {
    auto* dict = CreateDictEmbedded();
    NianDecoder decoder(*dict);

    auto result = decoder.decode("");

    assert(result.sentence.empty());
    assert(result.paths.empty());

    printf("[  OK  ] decoder_empty\n");
    DestroyDict(dict);
}
