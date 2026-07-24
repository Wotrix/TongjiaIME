#include "input/analyzer/analyzer.h"

#include "input/analyzer/fuzzy/fuzzy_expander.h"
#include "input/analyzer/normalization/normalizer.h"
#include "input/analyzer/segmentation/segmenter.h"

#include <algorithm>
#include <cassert>
#include <cstddef>
#include <cstdint>
#include <utility>
#include <vector>

namespace nian::input::analyzer {
namespace {

struct RecognitionSummary {
    bool fully_recognized = false;
    bool has_incomplete_tail = false;
};

RecognitionSummary SummarizeRecognition(
    const AnalysisLattice& lattice,
    size_t normalized_length) {
    RecognitionSummary summary;
    if (normalized_length == 0 ||
        lattice.nodes.size() != normalized_length + 1) {
        return summary;
    }

    std::vector<uint8_t> complete_reachable(lattice.nodes.size(), 0);
    std::vector<uint8_t> incomplete_reachable(lattice.nodes.size(), 0);
    complete_reachable[0] = 1;

    for (size_t node_index = 0; node_index < lattice.nodes.size(); ++node_index) {
        if (complete_reachable[node_index] == 0 &&
            incomplete_reachable[node_index] == 0) {
            continue;
        }

        const AnalysisNode& node = lattice.nodes[node_index];
        const size_t first_edge = node.first_edge;
        const size_t edge_end = std::min(
            lattice.edges.size(),
            first_edge + static_cast<size_t>(node.edge_count));
        for (size_t edge_index = first_edge; edge_index < edge_end; ++edge_index) {
            const AnalysisEdge& edge = lattice.edges[edge_index];
            if (edge.to <= node_index || edge.to >= lattice.nodes.size()) {
                continue;
            }

            const bool recognized_edge =
                edge.kind == AnalysisKind::FullPinyin ||
                edge.kind == AnalysisKind::IncompletePinyin ||
                edge.kind == AnalysisKind::Separator;
            if (!recognized_edge) {
                continue;
            }

            if (edge.kind == AnalysisKind::IncompletePinyin) {
                if (complete_reachable[node_index] != 0 ||
                    incomplete_reachable[node_index] != 0) {
                    incomplete_reachable[edge.to] = 1;
                }
                continue;
            }

            if (complete_reachable[node_index] != 0) {
                complete_reachable[edge.to] = 1;
            }
            if (incomplete_reachable[node_index] != 0) {
                incomplete_reachable[edge.to] = 1;
            }
        }
    }

    summary.fully_recognized = complete_reachable.back() != 0;
    summary.has_incomplete_tail = incomplete_reachable.back() != 0;
    return summary;
}

} // namespace

NianAnalyzer::NianAnalyzer(
    std::shared_ptr<const AnalyzerResources> resources)
    : resources_(std::move(resources)) {
    assert(resources_ != nullptr);
}

AnalysisResult NianAnalyzer::Analyze(
    const InputSnapshot& input,
    const AnalyzerConfig& config) const {
    assert(resources_ != nullptr);

    NormalizedInput normalized = NormalizeInput(input);
    AnalysisDiagnostics diagnostics;
    diagnostics.invalid_character_count = normalized.invalid_character_count;

    AnalysisLattice lattice = BuildExactLattice(
        normalized, resources_->syllables(), config, diagnostics);
    if (config.enable_fuzzy) {
        lattice = AddFuzzyEdges(
            lattice, resources_->syllables(), config, diagnostics);
    }

    std::vector<AnalysisPath> paths = MaterializeTopPaths(
        lattice,
        config.max_materialized_paths,
        config.segmentation_beam_width,
        config.max_analysis_cost,
        diagnostics);
    const RecognitionSummary recognition = SummarizeRecognition(
        lattice, normalized.normalized_input.size());

    AnalysisResult result;
    result.resources = resources_;
    result.normalized_input = std::move(normalized.normalized_input);
    result.normalized_to_raw = std::move(normalized.normalized_to_raw);
    result.raw_to_normalized = std::move(normalized.raw_to_normalized);
    result.hard_boundaries = std::move(normalized.hard_boundaries);
    result.lattice = std::move(lattice);
    result.top_paths = std::move(paths);
    result.diagnostics = diagnostics;
    result.fully_recognized = recognition.fully_recognized;
    result.has_incomplete_tail = recognition.has_incomplete_tail;
    return result;
}

const AnalyzerResources& NianAnalyzer::resources() const noexcept {
    assert(resources_ != nullptr);
    return *resources_;
}

} // namespace nian::input::analyzer
