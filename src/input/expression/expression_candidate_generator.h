#ifndef NIAN_INPUT_EXPRESSION_EXPRESSION_CANDIDATE_GENERATOR_H_
#define NIAN_INPUT_EXPRESSION_EXPRESSION_CANDIDATE_GENERATOR_H_

#include "input/expression/expression.h"
#include "input/expression/expression_context.h"
#include "input/expression/expression_knowledge_base.h"

#include <string>
#include <vector>

namespace nian::input::expression {

class ExpressionCandidateGenerator {
public:
    std::vector<ExpressionCandidate> Generate(
        const std::string& text,
        const ExpressionContext& context,
        const std::vector<KnowledgeExpression>& entries) const;
};

} // namespace nian::input::expression

#endif
