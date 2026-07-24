#include "input/analyzer/segmentation/segmenter.h"

#include <algorithm>
#include <cstdint>
#include <limits>
#include <string_view>
#include <utility>

namespace nian::input::analyzer {
namespace {

uint32_t SaturatingUint32(size_t value) {
    const size_t maximum = std::numeric_limits<uint32_t>::max();
    return static_cast<uint32_t>(std::min(value, maximum));
}

void AddPrunedCount(AnalysisDiagnostics& diagnostics, size_t count) {
    const uint64_t total = static_cast<uint64_t>(diagnostics.pruned_edge_count) +
                           static_cast<uint64_t>(count);
    diagnostics.pruned_edge_count = static_cast<uint32_t>(
        std::min<uint64_t>(total, std::numeric_limits<uint32_t>::max()));
}

InputSpan MakeSpan(const NormalizedInput& input, size_t begin, size_t end) {
    const size_t raw_begin = begin < input.normalized_to_raw.size()
                                 ? input.normalized_to_raw[begin]
                                 : begin;
    const size_t raw_end = end < input.normalized_to_raw.size()
                               ? input.normalized_to_raw[end]
                               : end;
    return InputSpan{
        SaturatingUint32(raw_begin),
        SaturatingUint32(raw_end),
        SaturatingUint32(begin),
        SaturatingUint32(end),
    };
}

size_t MaximumSyllableLength(const SyllableInventory& inventory) {
    size_t maximum = 0;
    for (size_t index = 0; index < inventory.size(); ++index) {
        maximum = std::max(
            maximum,
            inventory.Resolve(static_cast<SyllableId>(index)).size());
    }
    return maximum;
}

bool EdgePriority(const AnalysisEdge& lhs, const AnalysisEdge& rhs) {
    if (lhs.cost != rhs.cost) {
        return lhs.cost < rhs.cost;
    }
    if (lhs.kind != rhs.kind) {
        return lhs.kind == AnalysisKind::FullPinyin;
    }
    if (lhs.to != rhs.to) {
        return lhs.to > rhs.to;
    }
    return lhs.syllable < rhs.syllable;
}

struct PathState {
    float cost = 0.0f;
    size_t previous = std::numeric_limits<size_t>::max();
    EdgeId edge = 0;
    uint32_t edge_count = 0;
};

bool PathPriority(const PathState& lhs, const PathState& rhs) {
    if (lhs.cost != rhs.cost) {
        return lhs.cost < rhs.cost;
    }
    if (lhs.edge_count != rhs.edge_count) {
        return lhs.edge_count < rhs.edge_count;
    }
    if (lhs.edge != rhs.edge) {
        return lhs.edge < rhs.edge;
    }
    return lhs.previous < rhs.previous;
}

} // namespace

AnalysisLattice BuildExactLattice(
    const NormalizedInput& input,
    const SyllableInventory& inventory,
    const AnalyzerConfig& config,
    AnalysisDiagnostics& diagnostics) {
    const std::string_view text(input.normalized_input);
    const size_t input_length = std::min(text.size(), kMaxSegmentationInputLength);
    const bool input_was_truncated = input_length < text.size();
    if (input_was_truncated) {
        AddPrunedCount(diagnostics, text.size() - input_length);
    }

    AnalysisLattice lattice;
    lattice.nodes.resize(input_length + 1);
    if (input_length == 0) {
        return lattice;
    }

    const size_t configured_edge_limit = std::min(
        config.max_edges_per_position, kMaxSegmentationEdgesPerNode);
    const size_t edge_limit = std::min(
        configured_edge_limit,
        static_cast<size_t>(std::numeric_limits<uint16_t>::max()));
    const size_t maximum_syllable_length = MaximumSyllableLength(inventory);

    std::vector<bool> boundary_at(input_length, false);
    for (const size_t boundary : input.hard_boundaries) {
        if (boundary < input_length) {
            boundary_at[boundary] = true;
        }
    }
    for (size_t offset = 0; offset < input_length; ++offset) {
        if (text[offset] == '\'') {
            boundary_at[offset] = true;
        }
    }

    std::vector<std::vector<AnalysisEdge>> outgoing(input_length + 1);
    std::vector<bool> reachable(input_length + 1, false);
    reachable[0] = true;

    for (size_t begin = 0; begin < input_length; ++begin) {
        if (!reachable[begin]) {
            continue;
        }

        std::vector<AnalysisEdge> candidates;
        if (boundary_at[begin]) {
            AnalysisEdge separator;
            separator.to = static_cast<NodeId>(begin + 1);
            separator.span = MakeSpan(input, begin, begin + 1);
            separator.kind = AnalysisKind::Separator;
            separator.flags = kAnalysisExplicitBoundary;
            candidates.push_back(separator);
        } else {
            size_t segment_end = input_length;
            for (size_t offset = begin + 1; offset < input_length; ++offset) {
                if (boundary_at[offset]) {
                    segment_end = offset;
                    break;
                }
            }

            const size_t exact_end = std::min(
                segment_end, begin + maximum_syllable_length);
            for (size_t end = begin + 1; end <= exact_end; ++end) {
                const std::string_view piece(text.data() + begin, end - begin);
                const auto syllable = inventory.Find(piece);
                if (!syllable.has_value()) {
                    continue;
                }

                AnalysisEdge edge;
                edge.to = static_cast<NodeId>(end);
                edge.span = MakeSpan(input, begin, end);
                edge.syllable = *syllable;
                edge.kind = AnalysisKind::FullPinyin;
                edge.flags = kAnalysisExact;
                edge.cost = 0.0f;
                candidates.push_back(edge);
            }

            const bool reaches_real_tail = !input_was_truncated &&
                                           segment_end == input_length;
            const size_t tail_length = input_length - begin;
            if (reaches_real_tail && tail_length <= maximum_syllable_length) {
                const std::string_view tail(text.data() + begin, tail_length);
                if (!inventory.Find(tail).has_value() && inventory.IsPrefix(tail)) {
                    AnalysisEdge edge;
                    edge.to = static_cast<NodeId>(input_length);
                    edge.span = MakeSpan(input, begin, input_length);
                    edge.kind = AnalysisKind::IncompletePinyin;
                    edge.flags = kAnalysisGenerated;
                    edge.cost = config.incomplete_tail_cost;
                    candidates.push_back(edge);
                }
            }
        }

        std::sort(candidates.begin(), candidates.end(), EdgePriority);
        if (candidates.size() > edge_limit) {
            AddPrunedCount(diagnostics, candidates.size() - edge_limit);
            candidates.resize(edge_limit);
        }

        for (const auto& edge : candidates) {
            reachable[edge.to] = true;
        }
        outgoing[begin] = std::move(candidates);
    }

    size_t total_edges = 0;
    for (const auto& edges : outgoing) {
        total_edges += edges.size();
    }
    lattice.edges.reserve(total_edges);

    for (size_t node_index = 0; node_index < lattice.nodes.size(); ++node_index) {
        AnalysisNode& node = lattice.nodes[node_index];
        node.first_edge = static_cast<uint32_t>(lattice.edges.size());
        node.edge_count = static_cast<uint16_t>(outgoing[node_index].size());
        for (const auto& edge : outgoing[node_index]) {
            if (edge.kind == AnalysisKind::FullPinyin) {
                ++diagnostics.exact_edge_count;
            }
            lattice.edges.push_back(edge);
        }
    }

    return lattice;
}

std::vector<AnalysisPath> MaterializeTopPaths(
    const AnalysisLattice& lattice,
    size_t max_paths,
    size_t beam_width,
    float max_cost,
    AnalysisDiagnostics& diagnostics) {
    (void)diagnostics;
    if (lattice.nodes.size() <= 1 || lattice.edges.empty() ||
        max_paths == 0 || beam_width == 0 || max_cost < 0.0f) {
        return {};
    }

    max_paths = std::min(max_paths, kMaxMaterializedSegmentationPaths);
    beam_width = std::min(beam_width, kMaxSegmentationBeamWidth);

    std::vector<PathState> states;
    states.reserve(lattice.nodes.size() * beam_width);
    states.push_back(PathState{});

    std::vector<std::vector<size_t>> states_at(lattice.nodes.size());
    states_at[0].push_back(0);

    for (size_t node_index = 0; node_index < lattice.nodes.size(); ++node_index) {
        const AnalysisNode& node = lattice.nodes[node_index];
        const size_t first_edge = node.first_edge;
        const size_t edge_end = std::min(
            lattice.edges.size(), first_edge + static_cast<size_t>(node.edge_count));

        for (const size_t state_index : states_at[node_index]) {
            const PathState source = states[state_index];
            for (size_t edge_index = first_edge; edge_index < edge_end; ++edge_index) {
                const AnalysisEdge& edge = lattice.edges[edge_index];
                if (edge.to <= node_index || edge.to >= lattice.nodes.size()) {
                    continue;
                }

                const float cost = source.cost + edge.cost;
                if (cost > max_cost) {
                    continue;
                }

                PathState candidate;
                candidate.cost = cost;
                candidate.previous = state_index;
                candidate.edge = static_cast<EdgeId>(edge_index);
                candidate.edge_count = source.edge_count + 1;

                states.push_back(candidate);
                auto& destination = states_at[edge.to];
                destination.push_back(states.size() - 1);
                std::sort(
                    destination.begin(),
                    destination.end(),
                    [&states](size_t lhs, size_t rhs) {
                        return PathPriority(states[lhs], states[rhs]);
                    });
                if (destination.size() > beam_width) {
                    destination.resize(beam_width);
                }
            }
        }
    }

    const auto& complete_states = states_at.back();
    const size_t result_count = std::min(max_paths, complete_states.size());
    std::vector<AnalysisPath> paths;
    paths.reserve(result_count);

    for (size_t index = 0; index < result_count; ++index) {
        const PathState& complete = states[complete_states[index]];
        AnalysisPath path;
        path.total_cost = complete.cost;
        path.edges.reserve(complete.edge_count);

        size_t state_index = complete_states[index];
        while (states[state_index].previous != std::numeric_limits<size_t>::max()) {
            path.edges.push_back(states[state_index].edge);
            state_index = states[state_index].previous;
        }
        std::reverse(path.edges.begin(), path.edges.end());
        paths.push_back(std::move(path));
    }

    return paths;
}

} // namespace nian::input::analyzer
