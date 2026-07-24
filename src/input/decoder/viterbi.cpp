// nian-ime-core/src/input/decoder/viterbi.cpp
// Viterbi algorithm implementation

#include "input/decoder/viterbi.h"
#include <algorithm>
#include <cmath>
#include <limits>

namespace nian::input::decoder {

// Log probability of a word (higher frequency = higher probability)
double ViterbiDecoder::log_score(const engine::DictEntry& entry) {
    // Use log to avoid numerical underflow
    // Add 1 to avoid log(0)
    return std::log(static_cast<double>(entry.frequency) + 1.0);
}

double ViterbiDecoder::edge_score(const engine::DictEntry& entry) {
    return log_score(entry);
}

std::vector<Path> ViterbiDecoder::decode(const std::vector<DagNode>& dag, size_t top_k) {
    if (dag.empty()) {
        return {};
    }

    const size_t num_nodes = dag.size();
    const size_t end_node = num_nodes - 1;

    // dp[i] = list of top paths to reach node i
    std::vector<std::vector<Path>> dp(num_nodes);

    // Start node has one empty path
    dp[0].push_back(Path());

    // Process nodes in topological order (0, 1, 2, ...)
    for (size_t i = 0; i < num_nodes; ++i) {
        if (dp[i].empty()) continue;

        for (const auto& edge : dag[i].edges) {
            size_t j = edge.to;

            // For each candidate word on this edge
            for (const auto& candidate : edge.candidates) {
                double score = edge_score(candidate);

                // Extend each path that reaches node i
                for (const auto& path : dp[i]) {
                    Path new_path = path;
                    new_path.add_step(PathStep(
                        i, j, edge.pinyin, candidate.word, candidate.frequency, score
                    ));
                    dp[j].push_back(std::move(new_path));
                }
            }

            // Keep only top-K paths at node j (beam search)
            if (dp[j].size() > top_k) {
                std::partial_sort(dp[j].begin(), dp[j].begin() + top_k, dp[j].end(),
                    [](const Path& a, const Path& b) {
                        return a.total_score > b.total_score;
                    });
                dp[j].resize(top_k);
            }
        }
    }

    // Return paths that reach the end node
    auto& result = dp[end_node];
    std::sort(result.begin(), result.end(),
        [](const Path& a, const Path& b) {
            return a.total_score > b.total_score;
        });

    if (result.size() > top_k) {
        result.resize(top_k);
    }

    return result;
}

} // namespace nian::input::decoder
