// nian-ime-core/tests/unit/test_unified_ranker.cpp
// Unified ranking feature and final score tests

#include "input/expression/expression_ranker.h"
#include "input/ranker/feature_extractor.h"
#include "input/ranker/ranker.h"
#include "input/userdict/user_dictionary.h"
#include "input/ranker/ranking_feature.h"
#include "input/ranker/unified_ranker.h"

#include <cassert>
#include <cmath>
#include <cstdio>
#include <limits>

using nian::input::ranker::ClampNonnegativeWeight;
using nian::input::ranker::ClampUnitScore;
using nian::input::ranker::RankingConfig;
using nian::input::ranker::RankingFeature;
using nian::input::ranker::SanitizeRankingConfig;
using nian::input::ranker::SanitizeRankingFeature;
using nian::input::ranker::UnifiedRanker;

void test_ranking_feature_clamp_and_sanitize() {
    const double nan = std::numeric_limits<double>::quiet_NaN();
    const double infinity = std::numeric_limits<double>::infinity();

    assert(ClampUnitScore(nan) == 0.0);
    assert(ClampUnitScore(infinity) == 0.0);
    assert(ClampUnitScore(-0.1) == 0.0);
    assert(ClampUnitScore(0.0) == 0.0);
    assert(ClampUnitScore(0.25) == 0.25);
    assert(ClampUnitScore(2.0) == 1.0);

    const RankingFeature sanitized = SanitizeRankingFeature(
        RankingFeature{nan, infinity, -0.5, 0.0, 0.5, 1.5});
    assert(sanitized.dictionary_score == 0.0);
    assert(sanitized.user_score == 0.0);
    assert(sanitized.position_score == 0.0);
    assert(sanitized.language_model_score == 0.0);
    assert(sanitized.expression_score == 0.5);
    assert(sanitized.context_score == 1.0);
    std::printf("[  OK  ] ranking_feature_clamp_and_sanitize\n");
}

void test_ranking_config_clamp_and_sanitize() {
    const double nan = std::numeric_limits<double>::quiet_NaN();
    const double infinity = std::numeric_limits<double>::infinity();

    assert(ClampNonnegativeWeight(nan) == 0.0);
    assert(ClampNonnegativeWeight(infinity) == 0.0);
    assert(ClampNonnegativeWeight(-0.1) == 0.0);
    assert(ClampNonnegativeWeight(0.0) == 0.0);
    assert(ClampNonnegativeWeight(2.5) == 2.5);

    const RankingConfig sanitized = SanitizeRankingConfig(
        RankingConfig{nan, infinity, -0.5, 0.0, 2.0, -infinity});
    assert(sanitized.dictionary_weight == 0.0);
    assert(sanitized.user_weight == 0.0);
    assert(sanitized.position_weight == 0.0);
    assert(sanitized.language_model_weight == 0.0);
    assert(sanitized.expression_weight == 2.0);
    assert(sanitized.context_weight == 0.0);
    std::printf("[  OK  ] ranking_config_clamp_and_sanitize\n");
}

void test_unified_ranker_positive_weighted_sum() {
    const RankingFeature feature{0.2, 0.3, 0.4, 0.5, 0.6, 0.7};
    const RankingConfig config{2.0, 3.0, 4.0, 5.0, 6.0, 7.0};

    const UnifiedRanker ranker(config);
    assert(std::abs(ranker.score(feature) - 13.9) < 1e-12);
    std::printf("[  OK  ] unified_ranker_positive_weighted_sum\n");
}

void test_unified_ranker_weight_switch_reverses_ordering() {
    const RankingFeature dictionary_favored{1.0, 0.0, 0.0, 0.0, 0.0, 0.0};
    const RankingFeature expression_favored{0.0, 0.0, 0.0, 0.0, 1.0, 0.0};

    const UnifiedRanker dictionary_first(
        RankingConfig{2.0, 0.0, 0.0, 0.0, 1.0, 0.0});
    assert(dictionary_first.score(dictionary_favored) >
           dictionary_first.score(expression_favored));

    const UnifiedRanker expression_first(
        RankingConfig{1.0, 0.0, 0.0, 0.0, 2.0, 0.0});
    assert(expression_first.score(dictionary_favored) <
           expression_first.score(expression_favored));
    std::printf("[  OK  ] unified_ranker_weight_switch_reverses_ordering\n");
}

void test_unified_ranker_sanitizes_invalid_values() {
    const double nan = std::numeric_limits<double>::quiet_NaN();
    const double infinity = std::numeric_limits<double>::infinity();
    const UnifiedRanker ranker(
        RankingConfig{nan, infinity, -1.0, 2.0, 0.0, -infinity});

    const RankingFeature feature{nan, infinity, -0.5, 1.5, -infinity, 0.6};
    assert(ranker.score(feature) == 2.0);
    std::printf("[  OK  ] unified_ranker_sanitizes_invalid_values\n");
}
class FixedLanguageFeatureProvider final
    : public nian::input::ranker::ILanguageModelFeatureProvider {
public:
    double score(const nian::input::language::LanguageContext&,
                 const std::vector<std::string>& words) const override {
        return !words.empty() && words.back() == "preferred" ? 0.75 : 0.25;
    }
};

void test_feature_extractor_default_language_model_is_zero() {
    using namespace nian::input::ranker;

    const Candidate candidate{"plain", "plain", 100};
    const nian::input::language::LanguageContext context{};
    const FeatureExtractor extractor;
    const auto feature = extractor.extract_candidate({candidate, context, 0});

    assert(feature.language_model_score == 0.0);
    assert(feature.context_score == 0.0);
    std::printf("[  OK  ] feature_extractor_default_language_model_is_zero\n");
}

void test_feature_extractor_language_model_provider_is_positive_and_bounded() {
    using namespace nian::input::ranker;

    const FixedLanguageFeatureProvider provider;
    const FeatureExtractor extractor({}, &provider);
    const nian::input::language::LanguageContext context{{"previous"}};
    const Candidate candidate{"preferred", "preferred", 1, 0.0, 1, {"preferred"}};
    const auto feature = extractor.extract_candidate({candidate, context, 0});

    assert(feature.language_model_score == 0.75);
    assert(feature.context_score == 0.0);
    std::printf("[  OK  ] feature_extractor_language_model_provider_is_positive_and_bounded\n");
}

void test_unified_candidate_ranker_preserves_default_ordering() {
    using namespace nian::input::ranker;

    const CandidateRanker ranker;
    const auto ranked = ranker.rank({
        Candidate{"rare", "rare", 1},
        Candidate{"multi", "multi", 100, std::log(101.0) * 2.0, 2},
        Candidate{"complete", "complete", 100, std::log(101.0), 1},
        Candidate{"common", "common", 100000},
    });
    assert(ranked[0].word == "common");
    assert(ranked[1].word == "complete");
    assert(ranked[2].word == "multi");
    assert(ranked[3].word == "rare");
    std::printf("[  OK  ] unified_candidate_ranker_preserves_default_ordering\n");
}

void test_unified_candidate_ranker_user_learning_boosts_only_injected_dictionary() {
    using namespace nian::input::ranker;
    using nian::input::userdict::UserDictionary;

    const std::vector<Candidate> candidates = {
        Candidate{"static-high", "static", 100},
        Candidate{"learned", "learned", 10},
    };
    UserDictionary dictionary;
    CandidateRanker ranker(&dictionary);
    assert(ranker.rank(candidates).front().word == "static-high");
    for (uint32_t i = 0; i < 10; ++i) {
        dictionary.learn("learned", "learned");
    }
    assert(ranker.rank(candidates).front().word == "learned");

    Candidate forged{"forged", "forged", 100};
    forged.user_frequency = 100;
    assert(CandidateRanker().rank({forged}).front().user_frequency == 0);
    std::printf("[  OK  ] unified_candidate_ranker_user_learning_boosts_only_injected_dictionary\n");
}

void test_unified_candidate_ranker_default_lm_weight_without_provider_changes_nothing() {
    using namespace nian::input::ranker;

    RankingWeights weights;
    weights.language = 100.0;
    const std::vector<Candidate> candidates = {
        Candidate{"first", "first", 100},
        Candidate{"second", "second", 10},
    };
    const auto baseline = CandidateRanker().rank(candidates);
    const auto without_model = CandidateRanker(weights).rank(candidates);
    assert(baseline[0].word == without_model[0].word);
    assert(baseline[1].word == without_model[1].word);
    assert(without_model[0].language_score == 0.0);
    assert(without_model[1].language_score == 0.0);
    std::printf("[  OK  ] unified_candidate_ranker_default_lm_weight_without_provider_changes_nothing\n");
}

void test_unified_expression_score_and_history_change_expression_order() {
    using namespace nian::input::expression;

    ExpressionHistory history;
    for (int i = 0; i < 14; ++i) {
        history.RecordSelection("learned-expression");
    }

    ExpressionRanker ranker;
    ranker.SetHistory(&history);
    EmotionResult emotion;
    emotion.intensity = 1.0;
    const auto ranked = ranker.Rank({
        {"text", "base-expression", "neutral", 0.80},
        {"text", "learned-expression", "neutral", 0.20},
    }, emotion, "text");

    assert(ranked.front().expression == "learned-expression");
    assert(ranked.front().user_preference == 2.0);
    std::printf("[  OK  ] unified_expression_score_and_history_change_expression_order\n");
}

void test_unified_expression_ranking_does_not_change_normal_candidate_scores() {
    using nian::input::ranker::Candidate;
    using nian::input::ranker::CandidateRanker;
    using namespace nian::input::expression;

    CandidateRanker candidate_ranker;
    const double before = candidate_ranker.rank(
        {Candidate{"normal", "normal", 100}}).front().score;
    EmotionResult emotion;
    emotion.intensity = 1.0;
    ExpressionRanker().Rank(
        {{"text", "expression", "neutral", 1.0}}, emotion, "text");
    const double after = candidate_ranker.rank(
        {Candidate{"normal", "normal", 100}}).front().score;

    assert(before == after);
    std::printf("[  OK  ] unified_expression_ranking_does_not_change_normal_candidate_scores\n");
}

void test_unified_expression_equal_scores_preserve_provider_order() {
    using namespace nian::input::expression;

    EmotionResult emotion;
    emotion.intensity = 1.0;
    const auto ranked = ExpressionRanker().Rank({
        {"text", "first-provider-expression", "neutral", 0.5},
        {"text", "second-provider-expression", "neutral", 0.5},
    }, emotion, "text");

    assert(ranked[0].expression == "first-provider-expression");
    assert(ranked[1].expression == "second-provider-expression");
    std::printf("[  OK  ] unified_expression_equal_scores_preserve_provider_order\n");
}
