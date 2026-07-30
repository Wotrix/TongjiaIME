// NianIME ranker_v2 test: validates RankerConfig + score feature model
//
// Tests:
//  1. RankerConfig default weights produce expected ordering
//  2. RankerConfig tunable weights change ordering predictably
//  3. CandidateScore total() matches sum of components
//  4. High-frequency words ranked above low-frequency
//  5. ngram score integration affects ranking
//  6. Length penalty affects multi-segment candidates
//  7. RankerConfig alias is compatible with RankingWeights

#include "input/ranker/ranker.h"
#include "input/language/language_model.h"

#include <cassert>
#include <cmath>
#include <cstdio>
#include <limits>
#include <vector>

using nian::input::ranker::Candidate;
using nian::input::ranker::CandidateRanker;
using nian::input::ranker::CandidateScore;
using nian::input::ranker::RankerConfig;
using nian::input::ranker::RankingWeights;
using nian::input::language::LanguageContext;

// --- RankerConfig tests ---

void test_ranker_config_defaults() {
    RankerConfig config{};
    assert(std::abs(config.frequency - 1.0) < 1e-9);
    assert(std::abs(config.path - 1.0) < 1e-9);
    assert(std::abs(config.length - 0.25) < 1e-9);
    assert(std::abs(config.user_frequency - 2.0) < 1e-9);
    assert(std::abs(config.language - 0.4) < 1e-9);
    assert(config.min_user_frequency_for_bonus == 2);
    std::printf("[  OK  ] ranker_config_defaults\n");
}

void test_ranker_config_custom_weights() {
    RankerConfig config{};
    config.frequency = 5.0;
    config.path = 0.0;
    config.length = 0.0;
    CandidateRanker ranker(nullptr, nullptr, config);
    const auto ranked = ranker.rank({
        Candidate{"high", "hi", 10000},
        Candidate{"low", "lo", 1},
    });
    assert(ranked.size() == 2);
    assert(ranked[0].word == "high");
    std::printf("[  OK  ] ranker_config_custom_weights\n");
}

void test_score_feature_total_matches_components() {
    CandidateScore score;
    score.frequency_score = 1.5;
    score.path_score = 0.75;
    score.length_bonus = 0.25;
    score.user_frequency_bonus = 2.0;
    score.language_model_score = 0.4;

    const double expected = 1.5 + 0.75 + 0.25 + 2.0 + 0.4;
    assert(std::abs(score.total() - expected) < 1e-9);
    std::printf("[  OK  ] score_feature_total_matches_components\n");
}

void test_high_frequency_ranked_first() {
    CandidateRanker ranker;
    const auto ranked = ranker.rank({
        Candidate{"rare", "rare", 1},
        Candidate{"common", "common", 100000},
        Candidate{"medium", "medium", 1000},
    });
    assert(ranked.size() == 3);
    assert(ranked[0].word == "common");
    assert(ranked[1].word == "medium");
    assert(ranked[2].word == "rare");
    std::printf("[  OK  ] high_frequency_ranked_first\n");
}

void test_ngram_changes_ranking() {
    // Mock language model: prefers segment A over B
    class MockLangModel final : public nian::input::language::ILanguageModel {
    public:
        float score(const std::vector<std::string>& words) const override {
            if (!words.empty() && words.back() == "A") return -1.0;
            if (!words.empty() && words.back() == "B") return -10.0;
            return 0.0;
        }
    };
    MockLangModel mock;
    RankerConfig config{};
    config.frequency = 0.0;
    config.path = 0.0;
    config.length = 0.0;
    config.language = 1.0;
    CandidateRanker ranker(nullptr, &mock, config);
    const auto ranked = ranker.rank({
        Candidate{"B", "b", 10000},
        Candidate{"A", "a", 1},
    });
    assert(ranked.size() == 2);
    assert(ranked[0].word == "A");
    std::printf("[  OK  ] ngram_changes_ranking\n");
}

void test_length_penalty_multi_segment() {
    RankerConfig config{};
    config.frequency = 0.0;
    config.path = 0.0;
    config.length = 1.0;
    CandidateRanker ranker(nullptr, nullptr, config);
    const auto ranked = ranker.rank({
        Candidate{"longer", "lo", 100, 0.0, 3},
        Candidate{"shorter", "sh", 100, 0.0, 1},
    });
    assert(ranked.size() == 2);
    // shorter (length/1 = 1.0) > longer (length/3 = 0.33)
    assert(ranked[0].word == "shorter");
    std::printf("[  OK  ] length_penalty_multi_segment\n");
}

void test_ranker_config_is_ranking_weights() {
    RankerConfig rc{};
    rc.frequency = 2.0;
    RankingWeights rw = rc;
    assert(std::abs(rw.frequency - 2.0) < 1e-9);
    std::printf("[  OK  ] ranker_config_is_ranking_weights\n");
}
