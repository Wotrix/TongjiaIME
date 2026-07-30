#ifndef NIAN_INPUT_EXPRESSION_EXPRESSION_KNOWLEDGE_BASE_H_
#define NIAN_INPUT_EXPRESSION_EXPRESSION_KNOWLEDGE_BASE_H_

#include "input/expression/expression_context.h"

#include <string>
#include <vector>

namespace nian::input::expression {

struct KnowledgeExpression {
    std::string value;
    std::string type;
    double base_score = 0.0;
    double min_intensity = 1.0;
    double max_intensity = 3.0;
};

class ExpressionKnowledgeBase {
public:
    bool LoadFromJsonFile(const std::string& path, std::string* error = nullptr);
    std::vector<KnowledgeExpression> Find(const ExpressionContext& context) const;

private:
    struct Mapping {
        std::string scenario;
        std::string emotion;
        std::vector<KnowledgeExpression> expressions;
    };

    std::vector<Mapping> mappings_;
};

} // namespace nian::input::expression

#endif
