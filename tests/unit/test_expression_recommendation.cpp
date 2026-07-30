#include "input/expression/expression_candidate_generator.h"
#include "input/expression/expression_knowledge_base.h"
#include "input/expression/expression_ranker.h"
#include "input/expression/expression_recommendation_engine.h"
#include "input/expression/expression_context_analyzer.h"
#include "input/expression/expression_json.h"
#include "input/expression/scenario_detector.h"

#include <cassert>
#include <clocale>
#include <cstdio>
#include <cstring>
#include <limits>
#include <string>
#include <type_traits>
#include <vector>

namespace {

using nian::input::expression::json::Parse;
using nian::input::expression::json::Value;

using ExpressionRecommendationEngine =
    nian::input::expression::ExpressionRecommendationEngine;

static_assert(!std::is_copy_constructible<ExpressionRecommendationEngine>::value);
static_assert(!std::is_copy_assignable<ExpressionRecommendationEngine>::value);
static_assert(!std::is_move_constructible<ExpressionRecommendationEngine>::value);
static_assert(!std::is_move_assignable<ExpressionRecommendationEngine>::value);

void ExpectSameRankedExpressions(
    const std::vector<nian::input::expression::RankedExpression>& expected,
    const std::vector<nian::input::expression::RankedExpression>& actual) {
    assert(actual.size() == expected.size());
    for (std::size_t index = 0; index < expected.size(); ++index) {
        assert(actual[index].text == expected[index].text);
        assert(actual[index].expression == expected[index].expression);
        assert(actual[index].emotion == expected[index].emotion);
        assert(actual[index].type == expected[index].type);
        assert(actual[index].user_preference == expected[index].user_preference);
        assert(actual[index].score == expected[index].score);
        assert(actual[index].intensity == expected[index].intensity);
    }
}
void ExpectRejected(const std::string& input) {
    Value value;
    std::string error;
    assert(!Parse(input, &value, &error));
    assert(!error.empty());
}

class NumericLocaleGuard {
public:
    NumericLocaleGuard() {
        const char* current = std::setlocale(LC_NUMERIC, nullptr);
        if (current != nullptr) {
            saved_locale_ = current;
        }
    }

    ~NumericLocaleGuard() {
        if (!saved_locale_.empty()) {
            std::setlocale(LC_NUMERIC, saved_locale_.c_str());
        }
    }

private:
    std::string saved_locale_;
};

bool SetInstalledNonCDecimalLocale() {
    static const char* const kCandidates[] = {
        "German_Germany.1252", "de-DE", "de_DE.UTF-8",
        "French_France.1252", "fr-FR", "fr_FR.UTF-8",
        "Italian_Italy.1252", "it-IT", "it_IT.UTF-8",
        "Russian_Russia.1251", "ru-RU", "ru_RU.UTF-8",
    };

    for (const char* candidate : kCandidates) {
        if (std::setlocale(LC_NUMERIC, candidate) == nullptr) {
            continue;
        }
        const lconv* numeric = std::localeconv();
        if (numeric != nullptr && numeric->decimal_point != nullptr &&
            std::strcmp(numeric->decimal_point, ".") != 0) {
            return true;
        }
    }
    return false;
}

void test_expression_json_parses_schema_values() {
    Value value;
    std::string error;
    assert(Parse(
        R"({"version":1,"name":"success","enabled":true,"items":["完成",2]})",
        &value, &error));
    assert(value.is_object());
    assert(value.Find("version")->as_number() == 1.0);
    assert(value.Find("name")->as_string() == "success");
    assert(value.Find("enabled")->as_bool());
    assert(value.Find("items")->as_array().size() == 2);
    std::printf("[  OK  ] expression_json_parses_schema_values\n");
}

void test_expression_json_rejects_object_and_delimiter_errors() {
    ExpectRejected(R"({"duplicate":1,"duplicate":2})");
    ExpectRejected(R"({"missing_colon" 1})");
    ExpectRejected(R"({"missing_comma":1 "next":2})");
    ExpectRejected(R"({"trailing_comma":1,})");
    ExpectRejected("[1 2]");
    ExpectRejected("[1,]");
    std::printf("[  OK  ] expression_json_rejects_object_and_delimiter_errors\n");
}

void test_expression_json_rejects_trailing_data() {
    Value value;
    std::string error;
    assert(!Parse("{} trailing", &value, &error));
    assert(!error.empty());
    std::printf("[  OK  ] expression_json_rejects_trailing_data\n");
}

void test_expression_json_rejects_invalid_numbers() {
    ExpectRejected("");
    ExpectRejected("-");
    ExpectRejected("01");
    ExpectRejected("1.");
    ExpectRejected("1e");
    ExpectRejected("1e+");
    ExpectRejected("1e309");
    ExpectRejected("-1e309");
    std::printf("[  OK  ] expression_json_rejects_invalid_numbers\n");
}

void test_expression_json_rejects_invalid_string_encoding() {
    ExpectRejected(R"("\x")");
    ExpectRejected(R"("\u12G4")");
    ExpectRejected(std::string("\"line\nbreak\""));
    ExpectRejected(std::string("\"") + static_cast<char>(0xC0) + "\"");
    ExpectRejected(std::string("\"") + static_cast<char>(0xE2) +
                   static_cast<char>(0x28) + static_cast<char>(0xA1) + "\"");
    std::printf("[  OK  ] expression_json_rejects_invalid_string_encoding\n");
}

void test_expression_json_handles_utf16_surrogates() {
    Value value;
    std::string error;
    assert(Parse(R"("\uD83D\uDE00")", &value, &error));
    assert(value.is_string());
    assert(value.as_string() == std::string("\xF0\x9F\x98\x80"));

    ExpectRejected(R"("\uD83D")");
    ExpectRejected(R"("\uD83D\u0041")");
    ExpectRejected(R"("\uDE00")");
    std::printf("[  OK  ] expression_json_handles_utf16_surrogates\n");
}

void test_expression_json_requires_output_value() {
    std::string error;
    assert(!Parse("null", nullptr, &error));
    assert(!error.empty());
    std::printf("[  OK  ] expression_json_requires_output_value\n");
}

void test_expression_json_parses_json_decimal_independently_of_numeric_locale() {
    {
        Value value;
        std::string error;
        assert(Parse("1.5", &value, &error));
        assert(value.is_number());
        assert(value.as_number() == 1.5);
    }

    NumericLocaleGuard locale_guard;
    if (SetInstalledNonCDecimalLocale()) {
        Value value;
        std::string error;
        assert(Parse("1.5", &value, &error));
        assert(value.is_number());
        assert(value.as_number() == 1.5);
        std::printf("[  OK  ] expression_json_parses_json_decimal_under_non_c_locale\n");
        return;
    }

    std::printf("[ SKIP ] no installed non-C LC_NUMERIC locale; direct 1.5 parsing verified\n");
}

void test_scenario_detector_requires_compound_success_evidence() {
    nian::input::expression::ScenarioDetector detector;
    assert(detector.LoadFromJsonFile(
        "tests/unit/data/expression_recommendation/scenario.json"));
    assert(detector.Detect("终于完成项目了").scenario == "success");
    assert(detector.Detect("项目完成情况说明").scenario.empty());
    std::printf("[  OK  ] scenario_detector_requires_compound_success_evidence\n");
}

void test_context_analyzer_normalizes_emotion_and_strength() {
    nian::input::expression::ScenarioDetector detector;
    assert(detector.LoadFromJsonFile(
        "tests/unit/data/expression_recommendation/scenario.json"));
    nian::input::expression::ExpressionContextAnalyzer analyzer;
    analyzer.SetScenarioDetector(&detector);
    assert(analyzer.LoadEmotionRulesFromJsonFile("data/expression/emotion.json"));
    const auto mild = analyzer.Analyze("开心");
    const auto strong = analyzer.Analyze("真的太开心了！！！");
    const auto success = analyzer.Analyze("终于完成项目了");
    assert(mild.emotion == "joy");
    assert(strong.emotion == "joy");
    assert(strong.intensity > mild.intensity);
    assert(mild.scenario.empty());
    assert(strong.scenario.empty());
    assert(success.scenario == "success");
    assert(success.emotion == "joy");
    assert(success.intensity >= 1.0);
    std::printf("[  OK  ] context_analyzer_normalizes_emotion_and_strength\n");
}

void test_emotion_detector_strength_is_preserved_for_scenario_context() {
    nian::input::expression::ScenarioDetector detector;
    assert(detector.LoadFromJsonFile(
        "tests/unit/data/expression_recommendation/scenario.json"));
    nian::input::expression::ExpressionContextAnalyzer analyzer;
    analyzer.SetScenarioDetector(&detector);
    assert(analyzer.LoadEmotionRulesFromJsonFile("data/expression/emotion.json"));
    assert(analyzer.Analyze("谢谢你的帮助").intensity >= 1.0);
    std::printf("[  OK  ] emotion_detector_strength_is_preserved_for_scenario_context\n");
}

void test_scenario_detector_negative_keyword_overrides_threshold() {
    nian::input::expression::ScenarioDetector detector;
    assert(detector.LoadFromJsonFile(
        "tests/unit/data/expression_recommendation/scenario_review_rules.json"));
    const auto positive =
        detector.Detect("neg-alpha neg-beta neg-gamma neg-delta");
    assert(positive.scenario == "negative_invalidation");
    assert(positive.matched_keywords.size() == 4);
    assert(positive.confidence > 1.2);
    assert(detector.Detect(
               "neg-alpha neg-beta neg-gamma neg-delta neg-block")
               .scenario.empty());
    std::printf("[  OK  ] scenario_detector_negative_keyword_overrides_threshold\n");
}

void test_scenario_detector_deduplicates_configured_keywords() {
    nian::input::expression::ScenarioDetector detector;
    assert(detector.LoadFromJsonFile(
        "tests/unit/data/expression_recommendation/scenario_review_rules.json"));
    assert(detector.Detect("dup-token").scenario.empty());
    std::printf("[  OK  ] scenario_detector_deduplicates_configured_keywords\n");
}

void test_scenario_detector_applies_per_rule_thresholds() {
    nian::input::expression::ScenarioDetector detector;
    assert(detector.LoadFromJsonFile(
        "tests/unit/data/expression_recommendation/scenario_review_rules.json"));
    assert(detector.Detect("threshold-low").scenario == "threshold_low");
    assert(detector.Detect("threshold-high-a").scenario.empty());
    assert(detector.Detect("threshold-high-a threshold-high-b").scenario ==
           "threshold_high");
    std::printf("[  OK  ] scenario_detector_applies_per_rule_thresholds\n");
}

void test_scenario_detector_keeps_first_rule_on_exact_score_tie() {
    nian::input::expression::ScenarioDetector detector;
    assert(detector.LoadFromJsonFile(
        "tests/unit/data/expression_recommendation/scenario_review_rules.json"));
    assert(detector.Detect("tie-token").scenario == "tie_first");
    std::printf("[  OK  ] scenario_detector_keeps_first_rule_on_exact_score_tie\n");
}

void test_scenario_detector_keeps_rules_after_invalid_reload() {
    nian::input::expression::ScenarioDetector detector;
    std::string error;
    assert(detector.LoadFromJsonFile(
        "tests/unit/data/expression_recommendation/scenario_review_rules.json",
        &error));
    assert(detector.Detect("threshold-low").scenario == "threshold_low");
    assert(!detector.LoadFromJsonFile(
        "tests/unit/data/expression_recommendation/scenario_invalid_reload.json",
        &error));
    assert(!error.empty());
    assert(detector.Detect("threshold-low").scenario == "threshold_low");
    std::printf("[  OK  ] scenario_detector_keeps_rules_after_invalid_reload\n");
}

void test_context_analyzer_keeps_emotion_rules_after_invalid_reload() {
    nian::input::expression::ExpressionContextAnalyzer analyzer;
    std::string error;
    assert(analyzer.LoadEmotionRulesFromJsonFile(
        "tests/unit/data/expression_recommendation/emotion_review_rules.json",
        &error));
    assert(analyzer.Analyze("normal-positive").emotion == "joy");
    assert(!analyzer.LoadEmotionRulesFromJsonFile(
        "tests/unit/data/expression_recommendation/emotion_invalid_reload.json",
        &error));
    assert(!error.empty());
    assert(analyzer.Analyze("normal-positive").emotion == "joy");
    std::printf("[  OK  ] context_analyzer_keeps_emotion_rules_after_invalid_reload\n");
}

void test_context_analyzer_normalizes_all_task_two_emotions() {
    nian::input::expression::ExpressionContextAnalyzer analyzer;
    assert(analyzer.LoadEmotionRulesFromJsonFile(
        "tests/unit/data/expression_recommendation/emotion_review_rules.json"));

    struct NormalizationCase {
        const char* text;
        const char* expected_emotion;
    };
    const NormalizationCase cases[] = {
        {"normal-positive", "joy"},
        {"normal-success", "joy"},
        {"normal-encourage", "joy"},
        {"normal-sad", "sadness"},
        {"normal-angry", "anger"},
        {"normal-shocked", "surprise"},
        {"normal-sleep", "tired"},
        {"normal-tired", "tired"},
        {"normal-shy", "embarrassed"},
        {"normal-love", "love"},
        {"normal-gratitude", "gratitude"},
        {"normal-helpless", "helpless"},
    };
    for (const NormalizationCase& normalization_case : cases) {
        assert(analyzer.Analyze(normalization_case.text).emotion ==
               normalization_case.expected_emotion);
    }
    std::printf("[  OK  ] context_analyzer_normalizes_all_task_two_emotions\n");
}


void test_knowledge_base_returns_success_celebration_candidates() {
    nian::input::expression::ExpressionKnowledgeBase knowledge_base;
    assert(knowledge_base.LoadFromJsonFile(
        "tests/unit/data/expression_recommendation/expression_map.json"));
    const nian::input::expression::ExpressionContext context{
        "joy", "success", 2.0, {"终于", "完成"}};
    const auto entries = knowledge_base.Find(context);
    assert(!entries.empty());
    assert(entries.front().value == "🎉");
    nian::input::expression::ExpressionCandidateGenerator generator;
    const auto candidates = generator.Generate("终于完成项目了", context, entries);
    assert(!candidates.empty());
    assert(candidates.front().expression == "🎉");
    assert(candidates.front().score > 0.0 && candidates.front().score <= 1.0);
    std::printf("[  OK  ] knowledge_base_returns_success_celebration_candidates\n");
}

void test_knowledge_base_rejects_invalid_expression_type() {
    nian::input::expression::ExpressionKnowledgeBase knowledge_base;
    std::string error;
    assert(!knowledge_base.LoadFromJsonFile(
        "tests/unit/data/expression_recommendation/invalid_expression_map.json", &error));
    assert(!error.empty());
    std::printf("[  OK  ] knowledge_base_rejects_invalid_expression_type\n");
}

void test_knowledge_base_rejects_strict_schema_cases() {
    struct SchemaCase {
        const char* name;
        const char* path;
    };
    const SchemaCase cases[] = {
        {"non_object_root", "tests/unit/data/expression_recommendation/schema/non_object_root.json"},
        {"version_missing", "tests/unit/data/expression_recommendation/schema/version_missing.json"},
        {"version_wrong_type", "tests/unit/data/expression_recommendation/schema/version_wrong_type.json"},
        {"version_not_one", "tests/unit/data/expression_recommendation/schema/version_not_one.json"},
        {"mappings_missing", "tests/unit/data/expression_recommendation/schema/mappings_missing.json"},
        {"mappings_wrong_type", "tests/unit/data/expression_recommendation/schema/mappings_wrong_type.json"},
        {"mapping_non_object", "tests/unit/data/expression_recommendation/schema/mapping_non_object.json"},
        {"expression_non_object", "tests/unit/data/expression_recommendation/schema/expression_non_object.json"},
        {"empty_scenario", "tests/unit/data/expression_recommendation/schema/empty_scenario.json"},
        {"empty_emotion", "tests/unit/data/expression_recommendation/schema/empty_emotion.json"},
        {"empty_expressions", "tests/unit/data/expression_recommendation/schema/empty_expressions.json"},
        {"empty_value", "tests/unit/data/expression_recommendation/schema/empty_value.json"},
        {"duplicate_pair", "tests/unit/data/expression_recommendation/schema/duplicate_pair.json"},
        {"score_missing", "tests/unit/data/expression_recommendation/schema/score_missing.json"},
        {"score_wrong_type", "tests/unit/data/expression_recommendation/schema/score_wrong_type.json"},
        {"score_non_finite", "tests/unit/data/expression_recommendation/schema/score_non_finite.json"},
        {"score_below_zero", "tests/unit/data/expression_recommendation/schema/score_below_zero.json"},
        {"score_above_one", "tests/unit/data/expression_recommendation/schema/score_above_one.json"},
        {"min_intensity_wrong_type", "tests/unit/data/expression_recommendation/schema/min_intensity_wrong_type.json"},
        {"max_intensity_non_finite", "tests/unit/data/expression_recommendation/schema/max_intensity_non_finite.json"},
        {"min_intensity_below_one", "tests/unit/data/expression_recommendation/schema/min_intensity_below_one.json"},
        {"max_intensity_above_three", "tests/unit/data/expression_recommendation/schema/max_intensity_above_three.json"},
        {"min_intensity_above_max", "tests/unit/data/expression_recommendation/schema/min_intensity_above_max.json"},
    };

    for (const SchemaCase& schema_case : cases) {
        nian::input::expression::ExpressionKnowledgeBase knowledge_base;
        std::string error;
        assert(!knowledge_base.LoadFromJsonFile(schema_case.path, &error));
        assert(!error.empty());
    }
    std::printf("[  OK  ] knowledge_base_rejects_strict_schema_cases\n");
}

void test_knowledge_base_preserves_json_expression_order() {
    nian::input::expression::ExpressionKnowledgeBase knowledge_base;
    assert(knowledge_base.LoadFromJsonFile(
        "tests/unit/data/expression_recommendation/schema/valid_reverse_score_order.json"));

    const auto entries = knowledge_base.Find({"joy", "success", 2.0, {}});
    assert(entries.size() == 3);
    assert(entries[0].value == "low-first");
    assert(entries[0].base_score == 0.1);
    assert(entries[1].value == "high-second");
    assert(entries[1].base_score == 0.9);
    assert(entries[2].value == "middle-third");
    assert(entries[2].base_score == 0.5);
    std::printf("[  OK  ] knowledge_base_preserves_json_expression_order\n");
}

void test_knowledge_base_applies_default_and_inclusive_intensity_bounds() {
    nian::input::expression::ExpressionKnowledgeBase knowledge_base;
    assert(knowledge_base.LoadFromJsonFile(
        "tests/unit/data/expression_recommendation/schema/valid_defaults_and_boundaries.json"));

    const auto minimum_entries = knowledge_base.Find({"joy", "bounds", 1.0, {}});
    assert(minimum_entries.size() == 2);
    assert(minimum_entries[0].value == "default");
    assert(minimum_entries[0].min_intensity == 1.0);
    assert(minimum_entries[0].max_intensity == 3.0);
    assert(minimum_entries[1].value == "minimum");

    const auto maximum_entries = knowledge_base.Find({"joy", "bounds", 3.0, {}});
    assert(maximum_entries.size() == 2);
    assert(maximum_entries[0].value == "default");
    assert(maximum_entries[1].value == "maximum");
    std::printf("[  OK  ] knowledge_base_applies_default_and_inclusive_intensity_bounds\n");
}

void test_knowledge_base_allows_distinct_escaped_control_pairs() {
    nian::input::expression::ExpressionKnowledgeBase knowledge_base;
    std::string error;
    assert(knowledge_base.LoadFromJsonFile(
        "tests/unit/data/expression_recommendation/schema/valid_escaped_control_pairs.json",
        &error));
    assert(error.empty());
    const auto first_entries =
        knowledge_base.Find({"c", std::string("a") + '\x1f' + "b", 2.0, {}});
    assert(first_entries.size() == 1);
    assert(first_entries.front().value == "first");

    const auto second_entries =
        knowledge_base.Find({std::string("b") + '\x1f' + "c", "a", 2.0, {}});
    assert(second_entries.size() == 1);
    assert(second_entries.front().value == "second");

    assert(!knowledge_base.LoadFromJsonFile(
        "tests/unit/data/expression_recommendation/schema/duplicate_escaped_control_pair.json",
        &error));
    assert(!error.empty());
    std::printf("[  OK  ] knowledge_base_allows_distinct_escaped_control_pairs\n");
}

void test_knowledge_base_uses_exact_context_and_intensity_range() {
    nian::input::expression::ExpressionKnowledgeBase knowledge_base;
    assert(knowledge_base.LoadFromJsonFile(
        "tests/unit/data/expression_recommendation/expression_map.json"));

    const nian::input::expression::ExpressionContext exact{ "joy", "success", 3.0, {} };
    const auto exact_entries = knowledge_base.Find(exact);
    assert(exact_entries.size() == 1);
    assert(exact_entries.front().value == "🎉");

    const nian::input::expression::ExpressionContext no_scenario{ "joy", "thanks", 2.0, {} };
    assert(knowledge_base.Find(no_scenario).empty());

    const nian::input::expression::ExpressionContext no_emotion{ "gratitude", "success", 2.0, {} };
    assert(knowledge_base.Find(no_emotion).empty());
    std::printf("[  OK  ] knowledge_base_uses_exact_context_and_intensity_range\n");
}

void test_knowledge_base_keeps_valid_entries_after_invalid_reload() {
    nian::input::expression::ExpressionKnowledgeBase knowledge_base;
    std::string error;
    const nian::input::expression::ExpressionContext context{"joy", "success", 2.0, {}};
    assert(knowledge_base.LoadFromJsonFile(
        "tests/unit/data/expression_recommendation/expression_map.json", &error));
    const auto entries_before_reload = knowledge_base.Find(context);
    assert(entries_before_reload.size() == 2);

    assert(!knowledge_base.LoadFromJsonFile(
        "tests/unit/data/expression_recommendation/invalid_expression_map.json", &error));
    assert(!error.empty());
    const auto entries_after_reload = knowledge_base.Find(context);
    assert(entries_after_reload.size() == entries_before_reload.size());
    for (std::size_t index = 0; index < entries_before_reload.size(); ++index) {
        assert(entries_after_reload[index].value == entries_before_reload[index].value);
        assert(entries_after_reload[index].type == entries_before_reload[index].type);
        assert(entries_after_reload[index].base_score == entries_before_reload[index].base_score);
        assert(entries_after_reload[index].min_intensity == entries_before_reload[index].min_intensity);
        assert(entries_after_reload[index].max_intensity == entries_before_reload[index].max_intensity);
    }
    std::printf("[  OK  ] knowledge_base_keeps_valid_entries_after_invalid_reload\n");
}

void test_candidate_generator_clamps_base_scores_without_context_weighting() {
    const nian::input::expression::ExpressionContext context{
        "joy", "success", 3.0, {"history-does-not-apply"}};
    const std::vector<nian::input::expression::KnowledgeExpression> entries = {
        {"negative", "emoji", -0.5, 1.0, 3.0},
        {"above-one", "emoji", 1.5, 1.0, 3.0},
        {"nan", "emoji", std::numeric_limits<double>::quiet_NaN(), 1.0, 3.0},
        {"infinity", "emoji", std::numeric_limits<double>::infinity(), 1.0, 3.0},
        {"base-only", "kaomoji", 0.4, 1.0, 3.0},
    };

    nian::input::expression::ExpressionCandidateGenerator generator;
    const auto candidates = generator.Generate("完成了", context, entries);
    assert(candidates.size() == entries.size());
    const double expected_scores[] = {0.0, 1.0, 0.0, 0.0, 0.4};
    for (std::size_t index = 0; index < candidates.size(); ++index) {
        assert(candidates[index].emotion == context.emotion);
        assert(candidates[index].score == expected_scores[index]);
    }
    std::printf("[  OK  ] candidate_generator_clamps_base_scores_without_context_weighting\n");
}

void test_candidate_generator_formats_types_and_deduplicates_values() {
    const nian::input::expression::ExpressionContext context{
        "joy", "success", 2.0, {}};
    const std::vector<nian::input::expression::KnowledgeExpression> entries = {
        {"🎉", "emoji", 1.0, 1.0, 3.0},
        {"🎉", "kaomoji", 0.2, 1.0, 3.0},
        {"(≧▽≦)", "kaomoji", 0.8, 1.0, 3.0},
    };

    nian::input::expression::ExpressionCandidateGenerator generator;
    const auto candidates = generator.Generate("完成了", context, entries);
    assert(candidates.size() == 2);
    assert(candidates[0].text == "完成了 🎉");
    assert(candidates[0].type == nian::input::expression::ExpressionType::kAppend);
    assert(candidates[0].emotion == context.emotion);
    assert(candidates[0].score == 1.0);
    assert(candidates[1].text == "完成了((≧▽≦))");
    assert(candidates[1].type == nian::input::expression::ExpressionType::kSuffix);
    assert(candidates[1].emotion == context.emotion);
    assert(candidates[1].score == 0.8);
    std::printf("[  OK  ] candidate_generator_formats_types_and_deduplicates_values\n");
}

void test_recommendation_engine_recommends_success_expression() {
    nian::input::expression::ExpressionHistory history;
    nian::input::expression::ExpressionRanker ranker;
    ranker.SetHistory(&history);
    nian::input::expression::ExpressionRecommendationEngine engine;
    engine.SetRanker(&ranker);
    assert(engine.LoadDataDirectory("data/expression"));
    const auto results = engine.Recommend("终于完成项目了");
    assert(!results.empty());
    bool celebration = false;
    for (const auto& result : results) {
        celebration = celebration || result.expression == "🎉" || result.expression == "🥳";
    }
    assert(celebration);
    std::printf("[  OK  ] recommendation_engine_recommends_success_expression\n");
}

void test_recommendation_engine_recommends_complaint_and_thanks() {
    nian::input::expression::ExpressionRanker ranker;
    nian::input::expression::ExpressionRecommendationEngine engine;
    engine.SetRanker(&ranker);
    assert(engine.LoadDataDirectory("data/expression"));
    const auto complaint = engine.Recommend("这个bug又来了");
    const auto thanks = engine.Recommend("谢谢你的帮助");
    assert(!complaint.empty() && !thanks.empty());
    assert(complaint.front().emotion == "anger" || complaint.front().emotion == "helpless");
    assert(thanks.front().emotion == "gratitude");
    std::printf("[  OK  ] recommendation_engine_recommends_complaint_and_thanks\n");
}

void test_recommendation_engine_rejects_neutral_technical_text() {
    nian::input::expression::ExpressionRanker ranker;
    nian::input::expression::ExpressionRecommendationEngine engine;
    engine.SetRanker(&ranker);
    assert(engine.LoadDataDirectory("data/expression"));
    for (const char* text : {"人工智能发展", "python开发", "机器学习模型"}) {
        assert(engine.Recommend(text).empty());
    }
    std::printf("[  OK  ] recommendation_engine_rejects_neutral_technical_text\n");
}

void test_recommendation_engine_history_lifts_selected_expression() {
    nian::input::expression::ExpressionHistory history;
    nian::input::expression::ExpressionRanker ranker;
    ranker.SetHistory(&history);
    nian::input::expression::ExpressionRecommendationEngine engine;
    engine.SetRanker(&ranker);
    assert(engine.LoadDataDirectory("data/expression"));
    const auto before = engine.Recommend("终于完成项目了");
    assert(before.size() >= 2);
    const std::string preferred = before.back().expression;
    for (int i = 0; i < 8; ++i) {
        history.RecordSelection(preferred);
    }
    assert(engine.Recommend("终于完成项目了").front().expression == preferred);
    std::printf("[  OK  ] recommendation_engine_history_lifts_selected_expression\n");
}

void test_recommendation_engine_failed_reloads_keep_full_prior_state_and_name_file() {
    nian::input::expression::ExpressionRanker ranker;
    ExpressionRecommendationEngine engine;
    engine.SetRanker(&ranker);
    assert(engine.LoadDataDirectory("data/expression"));

    // This text is recognized by the production success rule. Every later-failing
    // fixture has a different valid scenario rule for "失败目录场景探针", so an
    // implementation that replaces scenario state before a later load fails is observable.
    const std::string probe = "终于完成项目了 失败目录场景探针";
    const auto before = engine.Recommend(probe);
    assert(!before.empty());

    struct FailedReload {
        const char* directory;
        const char* filename;
    };
    const FailedReload failed_reloads[] = {
        {"tests/unit/data/expression_recommendation/reload_failure_scenario",
         "scenario.json"},
        {"tests/unit/data/expression_recommendation/reload_failure_emotion",
         "emotion.json"},
        {"tests/unit/data/expression_recommendation/reload_failure_expression_map",
         "expression_map.json"},
    };

    for (const FailedReload& failed_reload : failed_reloads) {
        std::string error;
        assert(!engine.LoadDataDirectory(failed_reload.directory, &error));
        assert(error.find(failed_reload.filename) != std::string::npos);
        ExpectSameRankedExpressions(before, engine.Recommend(probe));
    }
    std::printf("[  OK  ] recommendation_engine_failed_reloads_keep_full_prior_state_and_name_file\n");
}
} // namespace

int main() {
    test_expression_json_parses_schema_values();
    test_expression_json_rejects_object_and_delimiter_errors();
    test_expression_json_rejects_trailing_data();
    test_expression_json_rejects_invalid_numbers();
    test_expression_json_rejects_invalid_string_encoding();
    test_expression_json_handles_utf16_surrogates();
    test_expression_json_requires_output_value();
    test_expression_json_parses_json_decimal_independently_of_numeric_locale();
    test_scenario_detector_requires_compound_success_evidence();
    test_context_analyzer_normalizes_emotion_and_strength();
    test_emotion_detector_strength_is_preserved_for_scenario_context();
    test_scenario_detector_negative_keyword_overrides_threshold();
    test_scenario_detector_deduplicates_configured_keywords();
    test_scenario_detector_applies_per_rule_thresholds();
    test_scenario_detector_keeps_first_rule_on_exact_score_tie();
    test_scenario_detector_keeps_rules_after_invalid_reload();
    test_context_analyzer_keeps_emotion_rules_after_invalid_reload();
    test_context_analyzer_normalizes_all_task_two_emotions();
    test_knowledge_base_returns_success_celebration_candidates();
    test_knowledge_base_rejects_invalid_expression_type();
    test_knowledge_base_rejects_strict_schema_cases();
    test_knowledge_base_preserves_json_expression_order();
    test_knowledge_base_applies_default_and_inclusive_intensity_bounds();
    test_knowledge_base_allows_distinct_escaped_control_pairs();
    test_knowledge_base_uses_exact_context_and_intensity_range();
    test_knowledge_base_keeps_valid_entries_after_invalid_reload();
    test_candidate_generator_clamps_base_scores_without_context_weighting();
    test_candidate_generator_formats_types_and_deduplicates_values();
    test_recommendation_engine_recommends_success_expression();
    test_recommendation_engine_recommends_complaint_and_thanks();
    test_recommendation_engine_rejects_neutral_technical_text();
    test_recommendation_engine_history_lifts_selected_expression();
    test_recommendation_engine_failed_reloads_keep_full_prior_state_and_name_file();
    return 0;
}
