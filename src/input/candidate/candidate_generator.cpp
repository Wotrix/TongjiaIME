#include "input/candidate/candidate_generator.h"

#include "input/analyzer/resources.h"

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <iterator>
#include <map>
#include <queue>
#include <string>
#include <string_view>
#include <tuple>
#include <utility>
#include <vector>

namespace nian::input::candidate {
namespace {

struct SpanKey {
    size_t start = 0;
    size_t end = 0;

    bool operator<(const SpanKey& other) const {
        return std::tie(start, end) < std::tie(other.start, other.end);
    }
};

bool CandidatePriority(const Candidate& lhs, const Candidate& rhs) {
    if (lhs.cost != rhs.cost) {
        return lhs.cost < rhs.cost;
    }
    if (lhs.frequency != rhs.frequency) {
        return lhs.frequency > rhs.frequency;
    }
    if (lhs.start_position != rhs.start_position) {
        return lhs.start_position < rhs.start_position;
    }
    if (lhs.end_position != rhs.end_position) {
        return lhs.end_position > rhs.end_position;
    }
    if (lhs.word != rhs.word) {
        return lhs.word < rhs.word;
    }
    if (lhs.pinyin != rhs.pinyin) {
        return lhs.pinyin < rhs.pinyin;
    }
    return lhs.source_tag < rhs.source_tag;
}

bool SameCandidate(const Candidate& lhs, const Candidate& rhs) {
    return lhs.word == rhs.word && lhs.pinyin == rhs.pinyin &&
           lhs.start_position == rhs.start_position &&
           lhs.end_position == rhs.end_position &&
           lhs.source_tag == rhs.source_tag;
}

void InsertBounded(
    std::vector<Candidate>& candidates,
    Candidate candidate,
    size_t limit) {
    const auto existing = std::find_if(
        candidates.begin(), candidates.end(),
        [&candidate](const Candidate& current) {
            return SameCandidate(current, candidate);
        });
    if (existing != candidates.end()) {
        if (CandidatePriority(candidate, *existing)) {
            *existing = std::move(candidate);
        }
    } else {
        candidates.push_back(std::move(candidate));
    }

    std::sort(candidates.begin(), candidates.end(), CandidatePriority);
    if (candidates.size() > limit) {
        candidates.resize(limit);
    }
}

struct TraversalState {
    size_t node = 0;
    std::string pinyin;
    float cost = 0.0f;
    size_t start = 0;
    size_t end = 0;
    bool has_syllable = false;
};

struct TraversalPriority {
    bool operator()(const TraversalState& lhs, const TraversalState& rhs) const {
        if (lhs.cost != rhs.cost) {
            return lhs.cost > rhs.cost;
        }
        if (lhs.node != rhs.node) {
            return lhs.node > rhs.node;
        }
        if (lhs.start != rhs.start) {
            return lhs.start > rhs.start;
        }
        if (lhs.end != rhs.end) {
            return lhs.end > rhs.end;
        }
        if (lhs.pinyin != rhs.pinyin) {
            return lhs.pinyin > rhs.pinyin;
        }
        return lhs.has_syllable < rhs.has_syllable;
    }
};

using StateKey = std::tuple<size_t, std::string, size_t, size_t, bool>;

bool RetainBestState(
    std::map<StateKey, float>& best_cost,
    const TraversalState& state) {
    StateKey key{
        state.node, state.pinyin, state.start, state.end, state.has_syllable};
    const auto existing = best_cost.find(key);
    if (existing != best_cost.end() && existing->second <= state.cost) {
        return false;
    }
    best_cost[std::move(key)] = state.cost;
    return true;
}

} // namespace

CandidateList GenerateCandidates(
    const analyzer::AnalysisResult& analysis,
    const engine::IDict& dictionary,
    const CandidateGeneratorConfig& config) {
    const size_t max_candidates = std::min(
        config.max_candidates, kMaxGeneratedCandidates);
    const size_t max_words_per_span = std::min(
        config.max_words_per_span, kMaxWordsPerCandidateSpan);
    if (max_candidates == 0 || max_words_per_span == 0 ||
        analysis.resources == nullptr || analysis.lattice.nodes.empty() ||
        !dictionary.is_open()) {
        return {};
    }

    const auto& inventory = analysis.resources->syllables();
    const auto& lattice = analysis.lattice;
    std::map<SpanKey, std::vector<Candidate>> candidates_by_span;
    size_t processed_states = 0;

    for (size_t start_node = 0;
         start_node < lattice.nodes.size() &&
         processed_states < kMaxCandidateTraversalStates;
         ++start_node) {
        std::priority_queue<
            TraversalState,
            std::vector<TraversalState>,
            TraversalPriority>
            frontier;
        std::map<StateKey, float> best_cost;
        TraversalState initial;
        initial.node = start_node;
        frontier.push(initial);
        RetainBestState(best_cost, initial);

        while (!frontier.empty() &&
               processed_states < kMaxCandidateTraversalStates) {
            TraversalState state = frontier.top();
            frontier.pop();
            ++processed_states;

            if (state.node >= lattice.nodes.size()) {
                continue;
            }
            const analyzer::AnalysisNode& node = lattice.nodes[state.node];
            const size_t first_edge = std::min<size_t>(
                node.first_edge, lattice.edges.size());
            const size_t edge_end = std::min(
                lattice.edges.size(),
                first_edge + static_cast<size_t>(node.edge_count));

            for (size_t edge_index = first_edge;
                 edge_index < edge_end;
                 ++edge_index) {
                const analyzer::AnalysisEdge& edge = lattice.edges[edge_index];
                if (edge.to <= state.node || edge.to >= lattice.nodes.size()) {
                    continue;
                }

                if (edge.kind == analyzer::AnalysisKind::Separator) {
                    if (!state.has_syllable) {
                        continue;
                    }
                    TraversalState next = state;
                    next.node = edge.to;
                    next.cost += edge.cost;
                    if (std::isfinite(next.cost) &&
                        RetainBestState(best_cost, next)) {
                        frontier.push(std::move(next));
                    }
                    continue;
                }

                if (edge.kind != analyzer::AnalysisKind::FullPinyin ||
                    edge.syllable == analyzer::kInvalidSyllableId) {
                    continue;
                }
                const std::string_view syllable = inventory.Resolve(edge.syllable);
                if (syllable.empty()) {
                    continue;
                }

                TraversalState next = state;
                next.node = edge.to;
                next.pinyin.append(syllable.data(), syllable.size());
                next.cost += edge.cost;
                if (!std::isfinite(next.cost)) {
                    continue;
                }
                if (!next.has_syllable) {
                    next.start = edge.span.normalized_begin;
                    next.has_syllable = true;
                }
                next.end = edge.span.normalized_end;

                auto exact = dictionary.search_exact(next.pinyin);
                std::sort(
                    exact.entries.begin(),
                    exact.entries.end(),
                    [](const auto& lhs, const auto& rhs) {
                        if (lhs.frequency != rhs.frequency) {
                            return lhs.frequency > rhs.frequency;
                        }
                        if (lhs.word != rhs.word) {
                            return lhs.word < rhs.word;
                        }
                        return lhs.pinyin < rhs.pinyin;
                    });
                const size_t lookup_count = std::min(
                    exact.entries.size(), max_words_per_span);
                auto& span_candidates = candidates_by_span[
                    SpanKey{next.start, next.end}];
                for (size_t entry_index = 0;
                     entry_index < lookup_count;
                     ++entry_index) {
                    const auto& entry = exact.entries[entry_index];
                    Candidate candidate;
                    candidate.word = entry.word;
                    candidate.pinyin = entry.pinyin;
                    candidate.frequency = entry.frequency;
                    candidate.start_position = next.start;
                    candidate.end_position = next.end;
                    // Set source tag based on ndict flags
                    static const char* kCategoryTags[] = {"common", "tech", "brand", "place", "internet"};
                    uint32_t cat_flags = entry.flags;
                    candidate.source_tag = (cat_flags < 5) ? kCategoryTags[cat_flags] : std::string("common");
                    candidate.cost = next.cost;
                    InsertBounded(
                        span_candidates,
                        std::move(candidate),
                        max_words_per_span);
                }

                const bool has_dictionary_prefix = dictionary.has_prefix(next.pinyin);
                if (has_dictionary_prefix && RetainBestState(best_cost, next)) {
                    frontier.push(std::move(next));
                }
            }
        }
    }

    CandidateList candidates;
    for (auto& [span, span_candidates] : candidates_by_span) {
        (void)span;
        candidates.insert(
            candidates.end(),
            std::make_move_iterator(span_candidates.begin()),
            std::make_move_iterator(span_candidates.end()));
    }
    std::sort(candidates.begin(), candidates.end(), CandidatePriority);
    if (candidates.size() > max_candidates) {
        candidates.resize(max_candidates);
    }
    return candidates;
}

} // namespace nian::input::candidate
