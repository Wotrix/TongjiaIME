#ifndef NIAN_INPUT_CANDIDATE_CANDIDATE_H_
#define NIAN_INPUT_CANDIDATE_CANDIDATE_H_

#include <cstddef>
#include <cstdint>
#include <optional>
#include <string>
#include <vector>

namespace nian::input::candidate {

enum class CandidateInputType : uint8_t {
    Unknown,
    Exact,
    Fuzzy,
    Mixed,
};

struct Candidate {
    std::string word;
    std::string pinyin;
    uint32_t frequency = 0;
    // UTF-8 byte offsets in AnalysisResult::normalized_input.
    size_t start_position = 0;
    size_t end_position = 0;
    std::optional<std::string> source_tag;
    float cost = 0.0f;

    // Decoder-integration score breakdown. Appended to keep existing source
    // initializers valid while reserving explicit extension points for later
    // language and user models.
    CandidateInputType input_type = CandidateInputType::Unknown;
    double decoder_score = 0.0;
    double lexical_score = 0.0;
    double rank_score = 0.0;
    double language_score = 0.0;
    double user_score = 0.0;
    double score = 0.0;
};

using CandidateList = std::vector<Candidate>;

} // namespace nian::input::candidate

#endif // NIAN_INPUT_CANDIDATE_CANDIDATE_H_
