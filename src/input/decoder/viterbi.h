// nian-ime-core/src/input/decoder/viterbi.h
// Viterbi algorithm for optimal path search

#ifndef NIAN_INPUT_DECODER_VITERBI_H_
#define NIAN_INPUT_DECODER_VITERBI_H_

#include "input/decoder/dag.h"
#include "input/decoder/path.h"
#include <cstddef>
#include <vector>

namespace nian::input::decoder {

// Viterbi decoder: finds top-K optimal paths through the DAG
class ViterbiDecoder {
public:
    // Decode: find top-K paths
    // Input: DAG, number of paths to return
    // Output: Top-K paths sorted by score
    static std::vector<Path> decode(const std::vector<DagNode>& dag, size_t top_k = 5);

private:
    // Calculate score for an edge
    // Higher frequency = higher score
    static double edge_score(const engine::DictEntry& entry);

    // Calculate path probability (log space to avoid underflow)
    static double log_score(const engine::DictEntry& entry);
};

} // namespace nian::input::decoder

#endif // NIAN_INPUT_DECODER_VITERBI_H_
