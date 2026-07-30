// nian-ime-core/tests/unit/ranker_category_test.cpp
// Category weight scoring tests for v0.2.5

#include <cassert>
#include <string>
#include <vector>

namespace {
#include "../../src/input/ranker/candidate_score.h"
}

using namespace nian::input::ranker;

static void test_default_weights_exist() {
    RankingWeights w;
    assert(w.brand_weight == 0.6);
    assert(w.place_weight == 0.5);
    assert(w.tech_weight == 0.4);
    assert(w.internet_weight == 0.7);
    assert(w.common_weight == 0.0);
    assert(w.frequency == 1.0);
    assert(w.language == 0.4);
}

static void test_total_includes_category_score() {
    CandidateScore s;
    s.frequency_score = 1.0;
    s.category_score = 0.5;
    assert(s.total() == 1.5);
}

static void test_candidate_default_tag_is_common() {
    Candidate c;
    assert(c.tag == "common");
}

static void test_candidate_tag_can_be_brand() {
    Candidate c;
    c.tag = "brand";
    assert(c.tag == "brand");
}

static void test_category_score_zero_for_common() {
    CandidateScore s;
    s.frequency_score = 1.0;
    s.category_score = 0.0;
    assert(s.total() == 1.0);
}

static void test_ranking_weights_configurable() {
    RankingWeights w;
    w.brand_weight = 0.99;
    w.place_weight = 0.88;
    w.tech_weight = 0.77;
    w.internet_weight = 0.66;
    assert(w.brand_weight == 0.99);
    assert(w.place_weight == 0.88);
    assert(w.tech_weight == 0.77);
    assert(w.internet_weight == 0.66);
}

static void test_rank_config_api_compatibility() {
    RankerConfig config;
    config.brand_weight = 0.5;
    assert(config.brand_weight == 0.5);
}

int main() {
    test_default_weights_exist();
    test_total_includes_category_score();
    test_candidate_default_tag_is_common();
    test_candidate_tag_can_be_brand();
    test_category_score_zero_for_common();
    test_ranking_weights_configurable();
    test_rank_config_api_compatibility();
    return 0;
}
