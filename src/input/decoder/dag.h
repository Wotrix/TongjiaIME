// nian-ime-core/src/input/decoder/dag.h
// Directed Acyclic Graph for pinyin segmentation

#ifndef NIAN_INPUT_DECODER_DAG_H_
#define NIAN_INPUT_DECODER_DAG_H_

#include "engine/nian_dict.h"
#include <cstddef>
#include <string>
#include <vector>

namespace nian::input::decoder {

// An edge in the DAG: represents a candidate word
struct DagEdge {
    size_t to;                          // Target node position
    std::string pinyin;                 // Pinyin (e.g., "nihao")
    std::vector<engine::DictEntry> candidates;  // Candidate words for this pinyin

    DagEdge(size_t target, std::string py)
        : to(target), pinyin(std::move(py)) {}
};

// A node in the DAG: represents a position in the pinyin string
struct DagNode {
    size_t position;                    // Position in pinyin string
    std::vector<DagEdge> edges;         // Outgoing edges

    explicit DagNode(size_t pos) : position(pos) {}
};

// DAG builder: constructs the graph from pinyin string
class DagBuilder {
public:
    // Build DAG from pinyin string
    // Input: "nihaoma"
    // Output: DAG with nodes at each position, edges for valid pinyin segments
    static std::vector<DagNode> build(const std::string& pinyin, engine::IDict& dict);

private:
    // Find all valid pinyin segments starting at position `start`
    // Returns list of (end_position, pinyin) pairs
    static std::vector<std::pair<size_t, std::string>> find_segments(
        const std::string& pinyin, size_t start, engine::IDict& dict);
};

} // namespace nian::input::decoder

#endif // NIAN_INPUT_DECODER_DAG_H_
