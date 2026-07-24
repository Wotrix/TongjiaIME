#ifndef NIAN_INPUT_ANALYZER_SEGMENTATION_SEGMENTER_H_
#define NIAN_INPUT_ANALYZER_SEGMENTATION_SEGMENTER_H_

#include "input/analyzer/config.h"
#include "input/analyzer/normalization/normalizer.h"
#include "input/analyzer/syllable/inventory.h"
#include "input/analyzer/types.h"

#include <cstddef>
#include <vector>

namespace nian::input::analyzer {

// Absolute safety limits for the standalone segmentation layer. Callers can
// request stricter limits through AnalyzerConfig and MaterializeTopPaths.
inline constexpr size_t kMaxSegmentationInputLength = 256;
inline constexpr size_t kMaxSegmentationEdgesPerNode = 64;
inline constexpr size_t kMaxMaterializedSegmentationPaths = 64;
inline constexpr size_t kMaxSegmentationBeamWidth = 128;

// Builds an owning CSR-style lattice. Construction uses temporary adjacency
// only locally; the returned lattice is not mutated by this module afterward.
AnalysisLattice BuildExactLattice(
    const NormalizedInput& input,
    const SyllableInventory& inventory,
    const AnalyzerConfig& config,
    AnalysisDiagnostics& diagnostics);

// Materializes a bounded number of complete paths without enumerating every
// possible segmentation. The lattice is consumed read-only.
std::vector<AnalysisPath> MaterializeTopPaths(
    const AnalysisLattice& lattice,
    size_t max_paths,
    size_t beam_width,
    float max_cost,
    AnalysisDiagnostics& diagnostics);

} // namespace nian::input::analyzer

#endif // NIAN_INPUT_ANALYZER_SEGMENTATION_SEGMENTER_H_
