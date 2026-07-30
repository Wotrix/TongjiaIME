#include "input/expression/expression_context_analyzer.h"
#include "input/expression/expression_json.h"
#include "input/expression/scenario_detector.h"

#include <cassert>
#include <clocale>
#include <cstdio>
#include <cstring>
#include <string>

namespace {

using nian::input::expression::json::Parse;
using nian::input::expression::json::Value;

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
    return 0;
}
