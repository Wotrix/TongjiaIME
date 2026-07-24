#ifndef NIAN_INPUT_CANDIDATE_CANDIDATE_GENERATOR_H_
#define NIAN_INPUT_CANDIDATE_CANDIDATE_GENERATOR_H_

#include "input/analyzer/types.h"
#include "input/candidate/candidate.h"

#include <cstddef>

namespace nian::input::lexicon {
class LexiconDict;
}

namespace nian::input::candidate {

inline constexpr size_t kMaxGeneratedCandidates = 4096;
inline constexpr size_t kMaxWordsPerCandidateSpan = 256;
inline constexpr size_t kMaxCandidateTraversalStates = 16384;

struct CandidateGeneratorConfig {
    size_t max_candidates = 128;
    size_t max_words_per_span = 16;
};

// Generates owning dictionary candidates from connected FullPinyin edges in
// the lattice. Results are deterministic and sorted by lower lattice cost,
// higher dictionary frequency, then stable lexical/span tie-breakers.
CandidateList GenerateCandidates(
    const analyzer::AnalysisResult& analysis,
    const lexicon::LexiconDict& lexicon,
    const CandidateGeneratorConfig& config = CandidateGeneratorConfig{});

} // namespace nian::input::candidate

#endif // NIAN_INPUT_CANDIDATE_CANDIDATE_GENERATOR_H_
