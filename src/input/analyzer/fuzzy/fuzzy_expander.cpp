#include "input/analyzer/fuzzy/fuzzy_expander.h"

#include "input/pinyin/fuzzy/fuzzy_match.h"

#include <algorithm>
#include <cstdint>
#include <cmath>
#include <limits>
#include <string>
#include <string_view>
#include <unordered_set>
#include <vector>

namespace nian::input::analyzer {
namespace {

bool StartsWith(std::string_view text, std::string_view prefix) {
    return text.size() >= prefix.size() &&
           text.substr(0, prefix.size()) == prefix;
}

bool MatchesInitialPair(
    std::string_view source,
    std::string_view target,
    std::string_view standard,
    std::string_view variant) {
    if (StartsWith(source, standard)) {
        const std::string expected =
            std::string(variant) + std::string(source.substr(standard.size()));
        if (target == expected) {
            return true;
        }
    }
    if (StartsWith(source, variant)) {
        const std::string expected =
            std::string(standard) + std::string(source.substr(variant.size()));
        return target == expected;
    }
    return false;
}

bool MatchesSingleInitialPair(
    std::string_view source,
    std::string_view target,
    char first,
    char second) {
    if (source.empty() || target.size() != source.size()) {
        return false;
    }
    const bool initial_matches =
        (source.front() == first && target.front() == second) ||
        (source.front() == second && target.front() == first);
    return initial_matches && source.substr(1) == target.substr(1);
}

bool IsEnabledInitialVariant(
    std::string_view source,
    std::string_view target,
    const AnalyzerConfig& config) {
    return (config.enable_fuzzy_zh_z &&
            MatchesInitialPair(source, target, "zh", "z")) ||
           (config.enable_fuzzy_ch_c &&
            MatchesInitialPair(source, target, "ch", "c")) ||
           (config.enable_fuzzy_sh_s &&
            MatchesInitialPair(source, target, "sh", "s")) ||
           (config.enable_fuzzy_l_n &&
            MatchesSingleInitialPair(source, target, 'l', 'n')) ||
           (config.enable_fuzzy_f_h &&
            MatchesSingleInitialPair(source, target, 'f', 'h'));
}

nian::input::pinyin::FuzzyConfig MakeLegacyFuzzyConfig(
    const AnalyzerConfig& config) {
    nian::input::pinyin::FuzzyConfig legacy;

    // The existing generator is reused as the canonical variant producer.
    // Its historical implementation groups the three digraph switches, so
    // enable generation when any one is requested and apply exact per-rule
    // filtering in IsEnabledInitialVariant.
    const bool enable_digraph_initials =
        config.enable_fuzzy_zh_z ||
        config.enable_fuzzy_ch_c ||
        config.enable_fuzzy_sh_s;
    legacy.enable_zh_z = enable_digraph_initials;
    legacy.enable_ch_c = enable_digraph_initials;
    legacy.enable_sh_s = enable_digraph_initials;
    legacy.enable_l_n = config.enable_fuzzy_l_n;
    legacy.enable_f_h = config.enable_fuzzy_f_h;
    legacy.enable_ang_an = false;
    legacy.enable_eng_en = false;
    legacy.enable_ing_in = false;
    return legacy;
}

size_t BoundedLimit(size_t requested, size_t absolute_limit) {
    return std::min(requested, absolute_limit);
}

uint32_t SaturatingUint32(size_t value) {
    const size_t maximum = std::numeric_limits<uint32_t>::max();
    return static_cast<uint32_t>(std::min(value, maximum));
}

void AddPrunedCount(AnalysisDiagnostics& diagnostics, size_t count) {
    const uint64_t combined =
        static_cast<uint64_t>(diagnostics.pruned_edge_count) + count;
    diagnostics.pruned_edge_count = static_cast<uint32_t>(
        std::min<uint64_t>(combined, std::numeric_limits<uint32_t>::max()));
}

std::vector<SyllableId> GenerateTargets(
    const AnalysisEdge& exact_edge,
    const SyllableInventory& inventory,
    const AnalyzerConfig& config,
    const nian::input::pinyin::FuzzyConfig& legacy_config) {
    std::vector<SyllableId> targets;
    if (exact_edge.kind != AnalysisKind::FullPinyin ||
        (exact_edge.flags & kAnalysisExact) == 0 ||
        (exact_edge.flags & kAnalysisFuzzy) != 0 ||
        exact_edge.syllable == kInvalidSyllableId) {
        return targets;
    }

    const std::string_view source = inventory.Resolve(exact_edge.syllable);
    if (source.empty()) {
        return targets;
    }

    const auto variants = nian::input::pinyin::generate_fuzzy_variants(
        std::string(source), legacy_config);
    std::unordered_set<SyllableId> seen;
    seen.reserve(variants.size());
    for (const std::string& variant : variants) {
        if (variant == source ||
            !IsEnabledInitialVariant(source, variant, config)) {
            continue;
        }
        const auto target = inventory.Find(variant);
        if (!target.has_value() || *target == exact_edge.syllable ||
            !seen.insert(*target).second) {
            continue;
        }
        targets.push_back(*target);
    }
    return targets;
}

} // namespace

AnalysisLattice AddFuzzyEdges(
    const AnalysisLattice& exact_lattice,
    const SyllableInventory& inventory,
    const AnalyzerConfig& config,
    AnalysisDiagnostics& diagnostics) {
    AnalysisLattice expanded;
    expanded.nodes.resize(exact_lattice.nodes.size());
    if (exact_lattice.nodes.empty()) {
        return expanded;
    }

    std::vector<std::vector<AnalysisEdge>> outgoing(exact_lattice.nodes.size());
    for (size_t node_index = 0; node_index < exact_lattice.nodes.size(); ++node_index) {
        const AnalysisNode& node = exact_lattice.nodes[node_index];
        const size_t first = std::min<size_t>(node.first_edge, exact_lattice.edges.size());
        const size_t end = std::min(
            first + static_cast<size_t>(node.edge_count),
            exact_lattice.edges.size());
        outgoing[node_index].insert(
            outgoing[node_index].end(),
            exact_lattice.edges.begin() + first,
            exact_lattice.edges.begin() + end);
    }

    if (config.enable_fuzzy) {
        const size_t per_exact_limit = BoundedLimit(
            config.max_fuzzy_edges_per_exact_edge,
            kMaxFuzzyEdgesPerExactEdge);
        const size_t per_position_limit = BoundedLimit(
            config.max_fuzzy_edges_per_position,
            kMaxFuzzyEdgesPerPosition);
        const size_t total_limit = BoundedLimit(
            config.max_total_fuzzy_edges,
            kMaxTotalFuzzyEdges);
        const float added_cost =
            std::isfinite(config.fuzzy_base_cost) &&
                    config.fuzzy_base_cost >= kMinimumFuzzyAddedCost
                ? config.fuzzy_base_cost
                : kMinimumFuzzyAddedCost;
        const auto legacy_config = MakeLegacyFuzzyConfig(config);
        size_t total_added = 0;

        for (size_t node_index = 0; node_index < exact_lattice.nodes.size(); ++node_index) {
            const size_t exact_count = outgoing[node_index].size();
            const size_t structural_capacity =
                std::numeric_limits<uint16_t>::max() - exact_count;
            const size_t position_budget =
                std::min(per_position_limit, structural_capacity);
            size_t position_added = 0;
            for (size_t edge_index = 0; edge_index < exact_count; ++edge_index) {
                const AnalysisEdge exact_edge = outgoing[node_index][edge_index];
                const auto targets = GenerateTargets(
                    exact_edge, inventory, config, legacy_config);
                const size_t available_at_position =
                    position_added < position_budget
                        ? position_budget - position_added
                        : 0;
                const size_t available_total =
                    total_added < total_limit ? total_limit - total_added : 0;
                const size_t retained = std::min(
                    targets.size(),
                    std::min(per_exact_limit,
                             std::min(available_at_position, available_total)));

                for (size_t target_index = 0; target_index < retained; ++target_index) {
                    AnalysisEdge fuzzy = exact_edge;
                    fuzzy.source_syllable = exact_edge.syllable;
                    fuzzy.syllable = targets[target_index];
                    fuzzy.flags = static_cast<uint16_t>(
                        (exact_edge.flags & ~kAnalysisExact) |
                        kAnalysisFuzzy |
                        kAnalysisGenerated);
                    fuzzy.added_cost = added_cost;
                    fuzzy.cost = exact_edge.cost + added_cost;
                    outgoing[node_index].push_back(fuzzy);
                    ++position_added;
                    ++total_added;
                }
                AddPrunedCount(diagnostics, targets.size() - retained);
            }
        }
        diagnostics.fuzzy_edge_count = SaturatingUint32(
            static_cast<size_t>(diagnostics.fuzzy_edge_count) + total_added);
    }

    size_t total_edges = 0;
    for (const auto& edges : outgoing) {
        total_edges += edges.size();
    }
    expanded.edges.reserve(total_edges);
    for (size_t node_index = 0; node_index < outgoing.size(); ++node_index) {
        AnalysisNode& output_node = expanded.nodes[node_index];
        output_node.first_edge = SaturatingUint32(expanded.edges.size());
        output_node.edge_count = static_cast<uint16_t>(std::min<size_t>(
            outgoing[node_index].size(),
            std::numeric_limits<uint16_t>::max()));
        output_node.flags = exact_lattice.nodes[node_index].flags;
        expanded.edges.insert(
            expanded.edges.end(),
            outgoing[node_index].begin(),
            outgoing[node_index].begin() + output_node.edge_count);
    }
    return expanded;
}

} // namespace nian::input::analyzer
