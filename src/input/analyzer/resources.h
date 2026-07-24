#ifndef NIAN_INPUT_ANALYZER_RESOURCES_H_
#define NIAN_INPUT_ANALYZER_RESOURCES_H_

#include "input/analyzer/adapters/legacy_split_adapter.h"
#include "input/analyzer/syllable/inventory.h"

#include <memory>

namespace nian::input::analyzer {

class AnalyzerResources {
public:
    AnalyzerResources();

    const SyllableInventory& syllables() const;
    const LegacySplitAdapter& legacy_split() const;

private:
    LegacySplitAdapter legacy_split_;
    SyllableInventory syllables_;
};

std::shared_ptr<const AnalyzerResources> CreateDefaultAnalyzerResources();

} // namespace nian::input::analyzer

#endif // NIAN_INPUT_ANALYZER_RESOURCES_H_
