#include "input/expression/expression_knowledge_base.h"

#include "input/expression/expression_json.h"

#include <cmath>
#include <fstream>
#include <iterator>
#include <set>
#include <string>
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
        SetError(error, "unable to open expression map: " + path);
        return false;
    }

    *contents = std::string(std::istreambuf_iterator<char>(input),
                            std::istreambuf_iterator<char>());
    if (!input.good() && !input.eof()) {
        SetError(error, "unable to read expression map: " + path);
        return false;
    }
    return true;
}

bool IsFiniteUnitScore(const Value* value) {
    return value != nullptr && value->is_number() &&
           std::isfinite(value->as_number()) && value->as_number() >= 0.0 &&
           value->as_number() <= 1.0;
}

bool ReadIntensityBound(const Value* value,
                        const char* field,
                        double default_value,
                        double* output,
                        std::string* error) {
    if (value == nullptr) {
        *output = default_value;
        return true;
    }
    if (!value->is_number() || !std::isfinite(value->as_number()) ||
        value->as_number() < 1.0 || value->as_number() > 3.0) {
        SetError(error, std::string(field) + " must be finite and within [1.0, 3.0]");
        return false;
    }
    *output = value->as_number();
    return true;
}

} // namespace

bool ExpressionKnowledgeBase::LoadFromJsonFile(const std::string& path,
                                                std::string* error) {
    if (error != nullptr) {
        error->clear();
    }

    std::string contents;
    if (!ReadFile(path, &contents, error)) {
        return false;
    }

    Value root;
    std::string parse_error;
    if (!json::Parse(contents, &root, &parse_error)) {
        SetError(error, "invalid expression map JSON: " + parse_error);
        return false;
    }
    if (!root.is_object()) {
        SetError(error, "expression map JSON root must be an object");
        return false;
    }

    const Value* version = root.Find("version");
    if (version == nullptr || !version->is_number() ||
        !std::isfinite(version->as_number()) || version->as_number() != 1.0) {
        SetError(error, "expression map JSON version must be 1");
        return false;
    }

    const Value* mappings = root.Find("mappings");
    if (mappings == nullptr || !mappings->is_array()) {
        SetError(error, "mappings must be an array");
        return false;
    }

    std::vector<Mapping> parsed_mappings;
    std::set<std::pair<std::string, std::string>> mapping_keys;
    for (const Value& mapping : mappings->as_array()) {
        if (!mapping.is_object()) {
            SetError(error, "each mapping must be an object");
            return false;
        }

        const Value* scenario = mapping.Find("scenario");
        const Value* emotion = mapping.Find("emotion");
        const Value* expressions = mapping.Find("expressions");
        if (scenario == nullptr || !scenario->is_string() || scenario->as_string().empty() ||
            emotion == nullptr || !emotion->is_string() || emotion->as_string().empty()) {
            SetError(error, "mapping scenario and emotion must be non-empty strings");
            return false;
        }
        if (expressions == nullptr || !expressions->is_array() ||
            expressions->as_array().empty()) {
            SetError(error, "mapping expressions must be a non-empty array");
            return false;
        }

        const auto mapping_key = std::make_pair(scenario->as_string(), emotion->as_string());
        if (!mapping_keys.insert(mapping_key).second) {
            SetError(error, "scenario and emotion mapping pairs must be unique");
            return false;
        }

        Mapping parsed_mapping;
        parsed_mapping.scenario = scenario->as_string();
        parsed_mapping.emotion = emotion->as_string();
        for (const Value& expression : expressions->as_array()) {
            if (!expression.is_object()) {
                SetError(error, "each expression must be an object");
                return false;
            }

            const Value* value = expression.Find("value");
            const Value* type = expression.Find("type");
            const Value* score = expression.Find("score");
            if (value == nullptr || !value->is_string() || value->as_string().empty()) {
                SetError(error, "expression value must be a non-empty string");
                return false;
            }
            if (type == nullptr || !type->is_string() ||
                (type->as_string() != "emoji" && type->as_string() != "kaomoji")) {
                SetError(error, "expression type must be emoji or kaomoji");
                return false;
            }
            if (!IsFiniteUnitScore(score)) {
                SetError(error, "expression score must be finite and within [0.0, 1.0]");
                return false;
            }

            KnowledgeExpression parsed_expression;
            parsed_expression.value = value->as_string();
            parsed_expression.type = type->as_string();
            parsed_expression.base_score = score->as_number();
            if (!ReadIntensityBound(expression.Find("min_intensity"), "min_intensity",
                                    1.0, &parsed_expression.min_intensity, error) ||
                !ReadIntensityBound(expression.Find("max_intensity"), "max_intensity",
                                    3.0, &parsed_expression.max_intensity, error)) {
                return false;
            }
            if (parsed_expression.min_intensity > parsed_expression.max_intensity) {
                SetError(error, "min_intensity must not exceed max_intensity");
                return false;
            }
            parsed_mapping.expressions.push_back(std::move(parsed_expression));
        }
        parsed_mappings.push_back(std::move(parsed_mapping));
    }

    mappings_ = std::move(parsed_mappings);
    return true;
}

std::vector<KnowledgeExpression> ExpressionKnowledgeBase::Find(
    const ExpressionContext& context) const {
    for (const Mapping& mapping : mappings_) {
        if (mapping.scenario != context.scenario || mapping.emotion != context.emotion) {
            continue;
        }

        std::vector<KnowledgeExpression> results;
        for (const KnowledgeExpression& expression : mapping.expressions) {
            if (context.intensity >= expression.min_intensity &&
                context.intensity <= expression.max_intensity) {
                results.push_back(expression);
            }
        }
        return results;
    }
    return {};
}

} // namespace nian::input::expression
