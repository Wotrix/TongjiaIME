#ifndef NIAN_INPUT_EXPRESSION_EXPRESSION_H_
#define NIAN_INPUT_EXPRESSION_EXPRESSION_H_

#include <string>
#include <vector>

namespace nian::input::expression {

enum class ExpressionType {
    kAppend,
    kSuffix,
    kReplace,
    kPrefix,
};

struct ExpressionCandidate {
    std::string text;
    std::string expression;
    std::string emotion;
    double score = 0.0;
    ExpressionType type = ExpressionType::kSuffix;
};

struct ExpressionEntry {
    std::string trigger;
    std::string expression;
    double score = 0.0;
    std::string emotion;
    ExpressionType type = ExpressionType::kSuffix;
};

struct RankedExpression {
    std::string text;
    std::string expression;
    std::string emotion;
    double score = 0.0;
    double intensity = 0.0;
    ExpressionType type = ExpressionType::kSuffix;
    double user_preference = 0.0;
};

} // namespace nian::input::expression

#endif
