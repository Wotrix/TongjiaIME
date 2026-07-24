#ifndef NIAN_INPUT_ANALYZER_FUZZY_FUZZY_EXPANDER_H_
#define NIAN_INPUT_ANALYZER_FUZZY_FUZZY_EXPANDER_H_

#include "input/analyzer/config.h"
#include "input/analyzer/syllable/inventory.h"
#include "input/analyzer/types.h"

#include <cstddef>

namespace nian::input::analyzer {

// Absolute safety caps. AnalyzerConfig may request stricter limits.
inline constexpr size_t kMaxFuzzyEdgesPerExactEdge = 16;
inline constexpr size_t kMaxFuzzyEdgesPerPosition = 64;
inline constexpr size_t kMaxTotalFuzzyEdges = 4096;
inline constexpr float kMinimumFuzzyAddedCost = 0.0001f;

// Returns a new owning CSR lattice. All input edges are copied unchanged;
// bounded fuzzy alternatives are appended without mutating exact_lattice.
AnalysisLattice AddFuzzyEdges(
    const AnalysisLattice& exact_lattice,
    const SyllableInventory& inventory,
    const AnalyzerConfig& config,
    AnalysisDiagnostics& diagnostics);

} // namespace nian::input::analyzer

#endif // NIAN_INPUT_ANALYZER_FUZZY_FUZZY_EXPANDER_H_
