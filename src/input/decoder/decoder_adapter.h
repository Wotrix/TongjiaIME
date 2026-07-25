#ifndef NIAN_INPUT_DECODER_DECODER_ADAPTER_H_
#define NIAN_INPUT_DECODER_DECODER_ADAPTER_H_

#include "input/analyzer/types.h"
#include "input/candidate/candidate.h"
#include "input/language/language_model.h"

#include <cstddef>

namespace nian::input::ranker {
class CandidateRanker;
}

namespace nian::input::decoder {

inline constexpr size_t kMaxDecoderAdapterPoolCandidates = 4096;
inline constexpr size_t kMaxDecoderAdapterPaths = 1024;

struct CandidatePool {
    candidate::CandidateList candidates;
    size_t input_length = 0;
    size_t pruned_candidate_count = 0;
};

struct DecoderAdapterConfig {
    size_t max_pool_candidates = 512;
    size_t max_decoder_paths = 256;
};

// Extension point only. Task 7 does not provide a language model.
class ICandidateLanguageScorer {
public:
    virtual ~ICandidateLanguageScorer() = default;
    virtual double Score(const candidate::Candidate& candidate) const = 0;
};

// Stateless adapter from Analyzer/CandidateGenerator output to the existing
// DAG/Viterbi/Ranker contracts. Dependencies are non-owning and must outlive
// the adapter.
class DecoderAdapter {
public:
    explicit DecoderAdapter(
        const ranker::CandidateRanker& ranker,
        DecoderAdapterConfig config = DecoderAdapterConfig{},
        const ICandidateLanguageScorer* language_scorer = nullptr);

    CandidatePool BuildPool(
        const analyzer::AnalysisResult& analysis,
        const candidate::CandidateList& candidates) const;

    candidate::CandidateList Decode(
        const analyzer::AnalysisResult& analysis,
        const CandidatePool& pool,
        size_t top_k,
        const language::LanguageContext& context = {}) const;

private:
    const ranker::CandidateRanker* ranker_ = nullptr;
    DecoderAdapterConfig config_;
    const ICandidateLanguageScorer* language_scorer_ = nullptr;
};

} // namespace nian::input::decoder

#endif // NIAN_INPUT_DECODER_DECODER_ADAPTER_H_
