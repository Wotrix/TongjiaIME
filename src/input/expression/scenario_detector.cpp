#include "input/expression/scenario_detector.h"

#include "input/expression/expression_json.h"

#include <cmath>
#include <fstream>
#include <iterator>
#include <string>
#include <unordered_set>
#include <utility>
#include <vector>

namespace nian::input::expression {
namespace {

using json::Value;

void SetError(std::string* error, const std::string& message) {
    if (error != nullptr) {
        *error = message;
    }
}

bool ReadFile(const std::string& path, std::string* contents, std::string* error) {
    std::ifstream input(path, std::ios::binary);
    if (!input) {
        SetError(error, "unable to open scenario rules: " + path);
        return false;
    }

    *contents = std::string(std::istreambuf_iterator<char>(input),
                            std::istreambuf_iterator<char>());
    if (!input.good() && !input.eof()) {
        SetError(error, "unable to read scenario rules: " + path);
        return false;
    }
    return true;
}

bool ReadNonEmptyStringArray(const Value* value,
                             const std::string& field,
                             std::vector<std::string>* values,
                             std::string* error) {
    if (value == nullptr || !value->is_array()) {
        SetError(error, field + " must be an array of strings");
        return false;
    }

    std::vector<std::string> parsed;
    for (const Value& element : value->as_array()) {
        if (!element.is_string() || element.as_string().empty()) {
            SetError(error, field + " must contain non-empty strings");
            return false;
        }
        parsed.push_back(element.as_string());
    }

    *values = std::move(parsed);
    return true;
}

bool ReadCompoundPatterns(const Value* value,
                          std::vector<std::vector<std::string>>* patterns,
                          std::string* error) {
    if (value == nullptr || !value->is_array()) {
        SetError(error, "compound_patterns must be an array");
        return false;
    }

    std::vector<std::vector<std::string>> parsed;
    for (const Value& pattern : value->as_array()) {
        if (!pattern.is_array() || pattern.as_array().empty()) {
            SetError(error, "each compound pattern must be a non-empty string array");
            return false;
        }

        std::vector<std::string> words;
        if (!ReadNonEmptyStringArray(&pattern, "compound pattern", &words, error)) {
            return false;
        }
        parsed.push_back(std::move(words));
    }

    *patterns = std::move(parsed);
    return true;
}

void AppendDistinct(std::vector<std::string>* values,
                    std::unordered_set<std::string>* seen,
                    const std::string& value) {
    if (seen->insert(value).second) {
        values->push_back(value);
    }
}

} // namespace

bool ScenarioDetector::LoadFromJsonFile(const std::string& path,
                                        std::string* error) {
    std::string contents;
    if (!ReadFile(path, &contents, error)) {
        return false;
    }

    Value root;
    std::string parse_error;
    if (!json::Parse(contents, &root, &parse_error)) {
        SetError(error, "invalid scenario JSON: " + parse_error);
        return false;
    }
    if (!root.is_object()) {
        SetError(error, "scenario JSON root must be an object");
        return false;
    }

    const Value* version = root.Find("version");
    if (version == nullptr || !version->is_number() ||
        !std::isfinite(version->as_number()) || version->as_number() != 1.0) {
        SetError(error, "scenario JSON version must be 1");
        return false;
    }

    const Value* scenarios = root.Find("scenarios");
    if (scenarios == nullptr || !scenarios->is_array()) {
        SetError(error, "scenarios must be an array");
        return false;
    }

    std::vector<Rule> parsed_rules;
    std::unordered_set<std::string> names;
    for (const Value& scenario : scenarios->as_array()) {
        if (!scenario.is_object()) {
            SetError(error, "each scenario must be an object");
            return false;
        }

        const Value* name = scenario.Find("name");
        if (name == nullptr || !name->is_string() || name->as_string().empty()) {
            SetError(error, "scenario name must be a non-empty string");
            return false;
        }
        if (!names.insert(name->as_string()).second) {
            SetError(error, "scenario names must be unique");
            return false;
        }

        const Value* minimum_confidence = scenario.Find("minimum_confidence");
        if (minimum_confidence == nullptr || !minimum_confidence->is_number() ||
            !std::isfinite(minimum_confidence->as_number()) ||
            minimum_confidence->as_number() < 0.0) {
            SetError(error, "minimum_confidence must be finite and non-negative");
            return false;
        }

        Rule rule;
        rule.name = name->as_string();
        rule.minimum_confidence = minimum_confidence->as_number();
        if (!ReadNonEmptyStringArray(scenario.Find("keywords"), "keywords",
                                     &rule.keywords, error) ||
            !ReadCompoundPatterns(scenario.Find("compound_patterns"),
                                  &rule.compound_patterns, error) ||
            !ReadNonEmptyStringArray(scenario.Find("negative_keywords"),
                                     "negative_keywords", &rule.negative_keywords,
                                     error) ||
            !ReadNonEmptyStringArray(scenario.Find("emotion_hints"),
                                     "emotion_hints", &rule.emotion_hints, error)) {
            return false;
        }
        parsed_rules.push_back(std::move(rule));
    }

    rules_ = std::move(parsed_rules);
    if (error != nullptr) {
        error->clear();
    }
    return true;
}

ScenarioResult ScenarioDetector::Detect(const std::string& text) const {
    ScenarioResult best;
    bool has_best = false;

    for (const Rule& rule : rules_) {
        bool has_negative_keyword = false;
        for (const std::string& negative_keyword : rule.negative_keywords) {
            if (text.find(negative_keyword) != std::string::npos) {
                has_negative_keyword = true;
                break;
            }
        }
        if (has_negative_keyword) {
            continue;
        }

        double confidence = 0.0;
        std::vector<std::string> matched_keywords;
        std::unordered_set<std::string> seen_matches;
        std::unordered_set<std::string> scored_keywords;
        for (const std::string& keyword : rule.keywords) {
            if (text.find(keyword) != std::string::npos) {
                if (scored_keywords.insert(keyword).second) {
                    confidence += 0.4;
                }
                AppendDistinct(&matched_keywords, &seen_matches, keyword);
            }
        }

        for (const std::vector<std::string>& pattern : rule.compound_patterns) {
            bool matched = true;
            for (const std::string& word : pattern) {
                if (text.find(word) == std::string::npos) {
                    matched = false;
                    break;
                }
            }
            if (!matched) {
                continue;
            }

            confidence += 1.2;
            for (const std::string& word : pattern) {
                AppendDistinct(&matched_keywords, &seen_matches, word);
            }
        }

        if (confidence < rule.minimum_confidence ||
            (has_best && confidence <= best.confidence)) {
            continue;
        }

        has_best = true;
        best.scenario = rule.name;
        best.matched_keywords = std::move(matched_keywords);
        best.emotion_hints = rule.emotion_hints;
        best.confidence = confidence;
    }

    return best;
}

} // namespace nian::input::expression