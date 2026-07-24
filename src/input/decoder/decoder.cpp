// nian-ime-core/src/input/decoder/decoder.cpp
// Main decoder implementation

#include "input/decoder/decoder.h"
#include "input/ranker/ranker.h"

#include <algorithm>
#include <cstdint>
#include <limits>
#include <utility>

namespace {

constexpr size_t kRerankPoolMultiplier = 4;

size_t rerank_pool_size(size_t final_top_k) {
    if (final_top_k == 0) {
        return 0;
    }

    const size_t max_size = std::numeric_limits<size_t>::max();
    if (final_top_k > max_size / kRerankPoolMultiplier) {
        return max_size;
    }

    return final_top_k * kRerankPoolMultiplier;
}

nian::input::ranker::Candidate to_rank_candidate(
    const nian::input::decoder::Path& path,
    size_t original_index) {
    uint64_t frequency_sum = 0;
    for (const auto& step : path.steps) {
        frequency_sum += step.frequency;
    }

    const size_t segment_count = std::max<size_t>(1, path.steps.size());

    nian::input::ranker::Candidate candidate;
    candidate.word = path.sentence();
    candidate.pinyin = path.segmentation();
    candidate.frequency = static_cast<uint32_t>(frequency_sum / segment_count);
    candidate.path_score = path.total_score;
    candidate.segment_count = segment_count;
    candidate.original_index = original_index;
    return candidate;
}

void rank_paths(std::vector<nian::input::decoder::Path>& paths) {
    std::vector<nian::input::ranker::Candidate> candidates;
    candidates.reserve(paths.size());

    for (size_t index = 0; index < paths.size(); ++index) {
        candidates.push_back(to_rank_candidate(paths[index], index));
    }

    const nian::input::ranker::CandidateRanker ranker;
    const auto ranked_candidates = ranker.rank(candidates);

    std::vector<nian::input::decoder::Path> ranked_paths;
    ranked_paths.reserve(paths.size());
    for (const auto& candidate : ranked_candidates) {
        ranked_paths.push_back(std::move(paths[candidate.original_index]));
    }

    paths = std::move(ranked_paths);
}

} // namespace

namespace nian::input::decoder {

NianDecoder::NianDecoder(engine::IDict& dict) : dict_(dict) {}

DecodeResult NianDecoder::decode(const std::string& pinyin, size_t top_k) {
    DecodeResult result;

    if (pinyin.empty()) {
        return result;
    }

    // Step 1: Build DAG
    std::vector<DagNode> dag = DagBuilder::build(pinyin, dict_);

    // Step 2: Viterbi search with a wider pool for post-decoder reranking
    result.paths = ViterbiDecoder::decode(dag, rerank_pool_size(top_k));

    // Step 3: Post-decoder candidate ranking
    rank_paths(result.paths);

    // Step 4: Keep the caller-requested final Top-K after reranking
    if (result.paths.size() > top_k) {
        result.paths.resize(top_k);
    }

    // Step 5: Extract best result
    if (!result.paths.empty()) {
        const Path& best = result.paths.front();
        result.sentence = best.sentence();
        result.segmentation = best.segmentation();
    }

    return result;
}

} // namespace nian::input::decoder
