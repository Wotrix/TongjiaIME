#include "input/decoder/decoder_adapter.h"

#include "engine/nian_dict.h"
#include "input/decoder/dag.h"
#include "input/decoder/viterbi.h"
#include "input/ranker/ranker.h"
#include "input/language/language_model.h"

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <limits>
#include <map>
#include <string>
#include <string_view>
#include <tuple>
#include <utility>
#include <vector>

namespace nian::input::decoder {
namespace {

using CandidateKey =
    std::tuple<size_t, size_t, std::string, std::string>;

bool PoolPriority(
    const candidate::Candidate& lhs,
    const candidate::Candidate& rhs) {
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

bool SamePoolCandidate(
    const candidate::Candidate& lhs,
    const candidate::Candidate& rhs) {
    return lhs.word == rhs.word && lhs.pinyin == rhs.pinyin &&
           lhs.start_position == rhs.start_position &&
           lhs.end_position == rhs.end_position;
}

CandidateKey MakeKey(const candidate::Candidate& candidate) {
    return CandidateKey{
        candidate.start_position,
        candidate.end_position,
        candidate.word,
        candidate.pinyin};
}

CandidateKey MakeKey(const PathStep& step) {
    return CandidateKey{step.start, step.end, step.word, step.pinyin};
}

uint32_t AdjustedFrequency(const candidate::Candidate& candidate) {
    const double cost = std::max(0.0, static_cast<double>(candidate.cost));
    const double weighted =
        (static_cast<double>(candidate.frequency) + 1.0) *
            std::exp(-cost) -
        1.0;
    if (!std::isfinite(weighted) ||
        weighted >= static_cast<double>(std::numeric_limits<uint32_t>::max())) {
        return std::numeric_limits<uint32_t>::max();
    }
    if (weighted <= 0.0) {
        return 0;
    }
    return static_cast<uint32_t>(weighted + 0.5);
}

size_t DecoderPathBudget(size_t top_k, size_t configured_limit) {
    constexpr size_t kRerankPoolMultiplier = 4;
    const size_t limit = std::min(configured_limit, kMaxDecoderAdapterPaths);
    if (top_k == 0 || limit == 0) {
        return 0;
    }
    if (top_k > limit / kRerankPoolMultiplier) {
        return limit;
    }
    return std::min(limit, top_k * kRerankPoolMultiplier);
}

std::vector<DagNode> BuildDecoderDag(
    const analyzer::AnalysisResult& analysis,
    const CandidatePool& pool) {
    std::vector<DagNode> dag;
    dag.reserve(pool.input_length + 1);
    for (size_t position = 0; position <= pool.input_length; ++position) {
        dag.emplace_back(position);
    }

    for (const auto& candidate : pool.candidates) {
        if (candidate.start_position >= dag.size() ||
            candidate.end_position >= dag.size()) {
            continue;
        }
        DagEdge edge(candidate.end_position, candidate.pinyin);
        edge.candidates.reserve(1);
        edge.candidates.emplace_back(
            candidate.word,
            candidate.pinyin,
            AdjustedFrequency(candidate));
        dag[candidate.start_position].edges.push_back(std::move(edge));
    }

    // Apostrophes occupy normalized offsets but are hard boundaries rather
    // than lexical candidates. A zero-score pass-through keeps the legacy
    // Viterbi topology intact; it is removed when paths are projected back.
    for (const size_t boundary : analysis.hard_boundaries) {
        if (boundary + 1 >= dag.size()) {
            continue;
        }
        DagEdge separator(boundary + 1, std::string{});
        separator.candidates.reserve(1);
        separator.candidates.emplace_back(
            std::string{}, std::string{}, 0);
        dag[boundary].edges.push_back(std::move(separator));
    }

    for (auto& node : dag) {
        std::sort(
            node.edges.begin(), node.edges.end(),
            [](const DagEdge& lhs, const DagEdge& rhs) {
                const uint32_t lhs_frequency = lhs.candidates.empty()
                    ? 0
                    : lhs.candidates.front().frequency;
                const uint32_t rhs_frequency = rhs.candidates.empty()
                    ? 0
                    : rhs.candidates.front().frequency;
                if (lhs.to != rhs.to) {
                    return lhs.to > rhs.to;
                }
                if (lhs_frequency != rhs_frequency) {
                    return lhs_frequency > rhs_frequency;
                }
                if (lhs.pinyin != rhs.pinyin) {
                    return lhs.pinyin < rhs.pinyin;
                }
                const std::string_view lhs_word = lhs.candidates.empty()
                    ? std::string_view{}
                    : std::string_view(lhs.candidates.front().word);
                const std::string_view rhs_word = rhs.candidates.empty()
                    ? std::string_view{}
                    : std::string_view(rhs.candidates.front().word);
                return lhs_word < rhs_word;
            });
    }
    return dag;
}

candidate::Candidate ProjectPath(
    const Path& path,
    const std::map<CandidateKey, const candidate::Candidate*>& lookup,
    size_t& lexical_step_count,
    std::vector<std::string>& words) {
    candidate::Candidate result;
    uint64_t frequency_sum = 0;
    size_t lexical_steps = 0;
    bool has_exact = false;
    bool has_fuzzy = false;
    bool source_initialized = false;
    bool source_consistent = true;
    std::optional<std::string> common_source;

    for (const auto& step : path.steps) {
        if (step.word.empty() && step.pinyin.empty()) {
            continue;
        }
        const auto found = lookup.find(MakeKey(step));
        if (found == lookup.end() || found->second == nullptr) {
            return {};
        }
        const candidate::Candidate& source = *found->second;
        if (lexical_steps == 0) {
            result.start_position = source.start_position;
        }
        result.end_position = source.end_position;
        result.word += source.word;
        words.push_back(source.word);
        result.pinyin += source.pinyin;
        result.cost += source.cost;
        result.decoder_score +=
            std::log1p(static_cast<double>(source.frequency)) -
            static_cast<double>(source.cost);
        frequency_sum += source.frequency;
        ++lexical_steps;

        const bool fuzzy =
            source.input_type == candidate::CandidateInputType::Fuzzy ||
            source.input_type == candidate::CandidateInputType::Mixed ||
            source.cost > 0.0f;
        has_fuzzy = has_fuzzy || fuzzy;
        has_exact = has_exact || !fuzzy;

        if (!source_initialized) {
            common_source = source.source_tag;
            source_initialized = true;
        } else if (common_source != source.source_tag) {
            source_consistent = false;
        }
    }

    if (lexical_steps == 0) {
        return {};
    }
    lexical_step_count = lexical_steps;
    result.frequency = static_cast<uint32_t>(
        std::min<uint64_t>(
            frequency_sum / lexical_steps,
            std::numeric_limits<uint32_t>::max()));
    if (has_fuzzy && has_exact) {
        result.input_type = candidate::CandidateInputType::Mixed;
    } else if (has_fuzzy) {
        result.input_type = candidate::CandidateInputType::Fuzzy;
    } else {
        result.input_type = candidate::CandidateInputType::Exact;
    }
    result.source_tag = source_consistent
        ? std::move(common_source)
        : std::optional<std::string>(std::string("decoder_adapter"));
    return result;
}

bool FinalPriority(
    const candidate::Candidate& lhs,
    const candidate::Candidate& rhs) {
    if (lhs.score != rhs.score) {
        return lhs.score > rhs.score;
    }
    if (lhs.decoder_score != rhs.decoder_score) {
        return lhs.decoder_score > rhs.decoder_score;
    }
    if (lhs.cost != rhs.cost) {
        return lhs.cost < rhs.cost;
    }
    if (lhs.frequency != rhs.frequency) {
        return lhs.frequency > rhs.frequency;
    }
    if (lhs.word != rhs.word) {
        return lhs.word < rhs.word;
    }
    if (lhs.pinyin != rhs.pinyin) {
        return lhs.pinyin < rhs.pinyin;
    }
    if (lhs.start_position != rhs.start_position) {
        return lhs.start_position < rhs.start_position;
    }
    return lhs.end_position < rhs.end_position;
}

bool SameFinalCandidate(
    const candidate::Candidate& lhs,
    const candidate::Candidate& rhs) {
    return lhs.word == rhs.word && lhs.pinyin == rhs.pinyin &&
           lhs.start_position == rhs.start_position &&
           lhs.end_position == rhs.end_position;
}

} // namespace

DecoderAdapter::DecoderAdapter(
    const ranker::CandidateRanker& ranker,
    DecoderAdapterConfig config,
    const ICandidateLanguageScorer* language_scorer)
    : ranker_(&ranker),
      config_(config),
      language_scorer_(language_scorer) {}

CandidatePool DecoderAdapter::BuildPool(
    const analyzer::AnalysisResult& analysis,
    const candidate::CandidateList& candidates) const {
    CandidatePool pool;
    pool.input_length = analysis.normalized_input.size();
    const size_t limit = std::min(
        config_.max_pool_candidates,
        kMaxDecoderAdapterPoolCandidates);
    if (limit == 0 || analysis.lattice.nodes.empty()) {
        pool.pruned_candidate_count = candidates.size();
        return pool;
    }

    candidate::CandidateList valid;
    valid.reserve(std::min(candidates.size(), limit));
    for (const auto& source : candidates) {
        const bool valid_candidate =
            !source.word.empty() && !source.pinyin.empty() &&
            source.start_position < source.end_position &&
            source.end_position <= pool.input_length &&
            source.end_position < analysis.lattice.nodes.size() &&
            std::isfinite(source.cost) && source.cost >= 0.0f;
        if (!valid_candidate) {
            ++pool.pruned_candidate_count;
            continue;
        }
        candidate::Candidate copy = source;
        copy.input_type = copy.cost > 0.0f
            ? candidate::CandidateInputType::Fuzzy
            : candidate::CandidateInputType::Exact;
        valid.push_back(std::move(copy));
    }

    std::sort(valid.begin(), valid.end(), PoolPriority);
    candidate::CandidateList deduplicated;
    deduplicated.reserve(std::min(valid.size(), limit));
    for (auto& current : valid) {
        const auto duplicate = std::find_if(
            deduplicated.begin(), deduplicated.end(),
            [&current](const candidate::Candidate& existing) {
                return SamePoolCandidate(existing, current);
            });
        if (duplicate != deduplicated.end()) {
            ++pool.pruned_candidate_count;
            continue;
        }
        if (deduplicated.size() == limit) {
            ++pool.pruned_candidate_count;
            continue;
        }
        deduplicated.push_back(std::move(current));
    }
    pool.candidates = std::move(deduplicated);
    return pool;
}

candidate::CandidateList DecoderAdapter::Decode(
    const analyzer::AnalysisResult& analysis,
    const CandidatePool& pool,
    size_t top_k,
    const language::LanguageContext& context) const {
    const size_t path_budget = DecoderPathBudget(
        top_k, config_.max_decoder_paths);
    if (ranker_ == nullptr || top_k == 0 || path_budget == 0 ||
        pool.input_length == 0 || pool.candidates.empty() ||
        pool.input_length != analysis.normalized_input.size() ||
        analysis.lattice.nodes.size() != pool.input_length + 1) {
        return {};
    }

    const std::vector<DagNode> dag = BuildDecoderDag(analysis, pool);
    const std::vector<Path> paths = ViterbiDecoder::decode(dag, path_budget);
    if (paths.empty()) {
        return {};
    }

    std::map<CandidateKey, const candidate::Candidate*> lookup;
    for (const auto& candidate : pool.candidates) {
        lookup.emplace(MakeKey(candidate), &candidate);
    }

    candidate::CandidateList projected;
    std::vector<size_t> segment_counts;
    std::vector<std::vector<std::string>> token_sequences;
    projected.reserve(paths.size());
    segment_counts.reserve(paths.size());
    token_sequences.reserve(paths.size());
    for (const auto& path : paths) {
        size_t lexical_step_count = 0;
        std::vector<std::string> words;
        candidate::Candidate candidate =
            ProjectPath(path, lookup, lexical_step_count, words);
        if (!candidate.word.empty()) {
            projected.push_back(std::move(candidate));
            segment_counts.push_back(lexical_step_count);
            token_sequences.push_back(std::move(words));
        }
    }
    if (projected.empty()) {
        return {};
    }

    std::vector<ranker::Candidate> rank_candidates;
    rank_candidates.reserve(projected.size());
    for (size_t index = 0; index < projected.size(); ++index) {
        const auto& candidate = projected[index];
        ranker::Candidate rank_candidate;
        rank_candidate.word = candidate.word;
        rank_candidate.pinyin = candidate.pinyin;
        rank_candidate.frequency = candidate.frequency;
        rank_candidate.path_score = candidate.decoder_score;
        rank_candidate.segment_count = segment_counts[index];
        rank_candidate.words = token_sequences[index];
        rank_candidate.source = candidate.source_tag.value_or(std::string{});
        rank_candidate.tag = candidate.source_tag.value_or(std::string{"common"});
        rank_candidate.original_index = index;
        rank_candidates.push_back(std::move(rank_candidate));
    }

    const auto ranked = ranker_->rank(rank_candidates, context);
    candidate::CandidateList results;
    results.reserve(std::min(top_k, ranked.size()));
    for (const auto& ranked_candidate : ranked) {
        if (ranked_candidate.original_index >= projected.size()) {
            continue;
        }
        candidate::Candidate result = projected[ranked_candidate.original_index];
        const ranker::CandidateScore breakdown = ranker_->score(ranked_candidate);
        result.lexical_score =
            breakdown.frequency_score + breakdown.length_bonus;
        result.user_score = breakdown.user_frequency_bonus;
        result.rank_score = ranked_candidate.score;
        if (language_scorer_ != nullptr) {
            const double language_score = language_scorer_->Score(result);
            result.language_score =
                std::isfinite(language_score) ? language_score : 0.0;
        }
        result.score = result.rank_score + result.language_score;
        results.push_back(std::move(result));
    }

    std::sort(results.begin(), results.end(), FinalPriority);
    candidate::CandidateList deduplicated;
    deduplicated.reserve(std::min(top_k, results.size()));
    for (auto& result : results) {
        const auto duplicate = std::find_if(
            deduplicated.begin(), deduplicated.end(),
            [&result](const candidate::Candidate& existing) {
                return SameFinalCandidate(existing, result);
            });
        if (duplicate != deduplicated.end()) {
            continue;
        }
        deduplicated.push_back(std::move(result));
        if (deduplicated.size() == top_k) {
            break;
        }
    }
    return deduplicated;
}

} // namespace nian::input::decoder
