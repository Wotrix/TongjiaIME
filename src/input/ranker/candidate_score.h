// nian-ime-core/src/input/ranker/candidate_score.h
// Candidate ranking data and score breakdown

#ifndef NIAN_INPUT_RANKER_CANDIDATE_SCORE_H_
#define NIAN_INPUT_RANKER_CANDIDATE_SCORE_H_

#include <cstddef>
#include <cstdint>
#include <string>
#include <utility>
#include <vector>

namespace nian::input::ranker {

// A lightweight projection of a decoder candidate for post-decoder ranking.
// tag/source are reserved for future models. user_frequency is populated from
// an injected UserDictionary and exposed for diagnostics.
struct Candidate {
    std::string word;
    std::string pinyin;
    uint32_t frequency = 0;
    double path_score = 0.0;
    size_t segment_count = 1;
    double score = 0.0;

    std::string tag = "common";
    std::string source;
    uint32_t user_frequency = 0;

    // Keeps the ranker independent from decoder::Path while allowing callers
    // to map ranked candidates back to their original decoder output.
    size_t original_index = 0;
    std::vector<std::string> words;
    double language_score = 0.0;

    Candidate() = default;

    Candidate(std::string candidate_word,
              std::string candidate_pinyin,
              uint32_t candidate_frequency,
              double decoder_path_score = 0.0,
              size_t lexical_segment_count = 1,
              std::vector<std::string> candidate_words = {})
        : word(std::move(candidate_word)),
          pinyin(std::move(candidate_pinyin)),
          frequency(candidate_frequency),
          path_score(decoder_path_score),
          segment_count(lexical_segment_count),
          words(std::move(candidate_words)) {}
};

struct CandidateScore {
    double frequency_score = 0.0;
    double path_score = 0.0;
    double length_bonus = 0.0;
    double user_frequency_bonus = 0.0;
    double language_model_score = 0.0;
    double category_score = 0.0;
    double context_score = 0.0;

    double total() const {
        return frequency_score + path_score + length_bonus + user_frequency_bonus +
            language_model_score + category_score + context_score;
    }
};

struct RankingWeights {
    double frequency = 1.0;
    double path = 1.0;
    double length = 0.25;
    double user_frequency = 2.0;
    double max_user_frequency_bonus = 6.0;
    uint32_t min_user_frequency_for_bonus = 2;
    double language = 0.4;
    double brand_weight = 0.6;
    double place_weight = 0.5;
    double tech_weight = 0.4;
    double internet_weight = 0.7;
    double common_weight = 0.0;
    double context_weight = 0.6;
};

using RankerConfig = RankingWeights;

} // namespace nian::input::ranker

#endif // NIAN_INPUT_RANKER_CANDIDATE_SCORE_H_
