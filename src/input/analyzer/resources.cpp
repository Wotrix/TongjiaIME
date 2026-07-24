#include "input/analyzer/resources.h"

#include <memory>

namespace nian::input::analyzer {

AnalyzerResources::AnalyzerResources()
    : legacy_split_(), syllables_(legacy_split_) {}

const SyllableInventory& AnalyzerResources::syllables() const {
    return syllables_;
}

const LegacySplitAdapter& AnalyzerResources::legacy_split() const {
    return legacy_split_;
}

std::shared_ptr<const AnalyzerResources> CreateDefaultAnalyzerResources() {
    return std::make_shared<AnalyzerResources>();
}

} // namespace nian::input::analyzer
