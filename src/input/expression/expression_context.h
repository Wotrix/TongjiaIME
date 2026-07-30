#ifndef NIAN_INPUT_EXPRESSION_EXPRESSION_CONTEXT_H_
#define NIAN_INPUT_EXPRESSION_EXPRESSION_CONTEXT_H_

#include <string>
#include <vector>

namespace nian::input::expression {

struct ExpressionContext {
    std::string emotion;
    std::string scenario;
    double intensity = 0.0;
    std::vector<std::string> keywords;
};

} // namespace nian::input::expression

#endif