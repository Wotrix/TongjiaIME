// nian-ime-core/src/input/decoder/dag.cpp
// DAG implementation

#include "input/decoder/dag.h"
#include "engine/nian_split.h"
#include <algorithm>

namespace nian::input::decoder {

std::vector<DagNode> DagBuilder::build(const std::string& pinyin, engine::IDict& dict) {
    std::vector<DagNode> dag;

    // Create nodes for each position (0 to pinyin.length())
    for (size_t i = 0; i <= pinyin.size(); ++i) {
        dag.emplace_back(i);
    }

    // For each position, find all valid pinyin segments
    for (size_t start = 0; start < pinyin.size(); ++start) {
        auto segments = find_segments(pinyin, start, dict);

        for (auto& seg : segments) {
            size_t end = seg.first;
            std::string& seg_pinyin = seg.second;

            // Create edge from start to end
            DagEdge edge(end, seg_pinyin);

            // Query dictionary for candidates
            engine::DictResult result = dict.search_exact(seg_pinyin);
            if (result.entries.empty()) {
                // Try prefix search for incomplete input
                result = dict.search_prefix(seg_pinyin, 5);
            }

            edge.candidates = std::move(result.entries);

            // Only add edge if we have candidates
            if (!edge.candidates.empty()) {
                dag[start].edges.push_back(std::move(edge));
            }
        }
    }

    return dag;
}

std::vector<std::pair<size_t, std::string>> DagBuilder::find_segments(
    const std::string& pinyin, size_t start, engine::IDict& dict) {

    std::vector<std::pair<size_t, std::string>> result;

    // Maximum pinyin length is 6 (e.g., "zhuang", "chuang", "shuang")
    static const size_t kMaxPinyinLen = 6;

    for (size_t len = 1; len <= kMaxPinyinLen && start + len <= pinyin.size(); ++len) {
        std::string segment = pinyin.substr(start, len);

        // Check if this is a valid pinyin prefix or complete pinyin
        const auto& prefix_set = engine::prefix_pinyin_set();
        const auto& intact_set = engine::intact_pinyin_set();

        if (intact_set.find(segment) != intact_set.end()) {
            // Complete valid pinyin syllable
            result.emplace_back(start + len, segment);
        } else if (prefix_set.find(segment) != prefix_set.end()) {
            // Valid prefix (may lead to longer pinyin)
            // Continue to find longer matches
        } else {
            // Invalid pinyin, stop searching
            break;
        }
    }

    // Also check for multi-syllable pinyin in dictionary
    // For example, "nihao" is not a single syllable but a valid word pinyin
    for (size_t len = 2; start + len <= pinyin.size(); ++len) {
        std::string segment = pinyin.substr(start, len);

        // Check if this exists in dictionary
        engine::DictResult dict_result = dict.search_exact(segment);
        if (!dict_result.entries.empty()) {
            result.emplace_back(start + len, segment);
        }
    }

    return result;
}

} // namespace nian::input::decoder
