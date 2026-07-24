#ifndef NIAN_INPUT_ANALYZER_ANALYZER_H_
#define NIAN_INPUT_ANALYZER_ANALYZER_H_

#include "input/analyzer/config.h"
#include "input/analyzer/resources.h"
#include "input/analyzer/types.h"

#include <memory>

namespace nian::input::analyzer {

// Stateless orchestration over immutable shared resources. Analyze() stores no
// per-request data in the analyzer, so one instance may be used concurrently
// for independent inputs.
class NianAnalyzer {
public:
    explicit NianAnalyzer(
        std::shared_ptr<const AnalyzerResources> resources);

    AnalysisResult Analyze(
        const InputSnapshot& input,
        const AnalyzerConfig& config = AnalyzerConfig{}) const;

    const AnalyzerResources& resources() const noexcept;

private:
    const std::shared_ptr<const AnalyzerResources> resources_;
};

} // namespace nian::input::analyzer

#endif // NIAN_INPUT_ANALYZER_ANALYZER_H_
