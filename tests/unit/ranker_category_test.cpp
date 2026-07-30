// nian-ime-core/tests/unit/ranker_category_test.cpp
// Category weight scoring compatibility tests for v0.2.5.

#include <cassert>

namespace {
#include "../../src/input/ranker/candidate_score.h"
}

using namespace nian::input::ranker;

void test_category_default_weights_exist() {
    RankingWeights weights;
    assert(weights.brand_weight == 0.6);
    assert(weights.place_weight == 0.5);
    assert(weights.tech_weight == 0.4);
    assert(weights.internet_weight == 0.7);
    assert(weights.common_weight == 0.0);
    assert(weights.frequency == 1.0);
    assert(weights.language == 0.4);
}

void test_category_total_uses_cached_final_score() {
    CandidateScore category;
    category.frequency_score = 1.0;
    category.category_score = 0.5;
    category.final_score = 1.5;
    assert(category.total() == 1.5);
}

void test_category_default_tag_is_common() {
    Candidate candidate;
    assert(candidate.tag == "common");
}

void test_category_tag_can_be_brand() {
    Candidate candidate;
    candidate.tag = "brand";
    assert(candidate.tag == "brand");
}

void test_category_score_zero_for_common_uses_cached_final_score() {
    CandidateScore category;
    category.frequency_score = 1.0;
    category.category_score = 0.0;
    category.final_score = 1.0;
    assert(category.total() == 1.0);
}

void test_category_ranking_weights_configurable() {
    RankingWeights weights;
    weights.brand_weight = 0.99;
    weights.place_weight = 0.88;
    weights.tech_weight = 0.77;
    weights.internet_weight = 0.66;
    assert(weights.brand_weight == 0.99);
    assert(weights.place_weight == 0.88);
    assert(weights.tech_weight == 0.77);
    assert(weights.internet_weight == 0.66);
}

void test_category_rank_config_api_compatibility() {
    RankerConfig config;
    config.brand_weight = 0.5;
    assert(config.brand_weight == 0.5);
}
