#ifndef NIAN_INPUT_ANALYZER_NORMALIZATION_NORMALIZER_H_
#define NIAN_INPUT_ANALYZER_NORMALIZATION_NORMALIZER_H_

#include "input/analyzer/types.h"

#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

namespace nian::input::analyzer {

// The returned data owns all strings and vectors; it does not retain a view of
// InputSnapshot::raw_input. All offsets are UTF-8 byte boundaries, not
// codepoint indices. normalized_to_raw is a boundary map of
// normalized_input.size() + 1 entries: each normalized byte's start maps to
// the raw byte that produced it, and its final entry is raw_input.size().
// raw_to_normalized is a boundary map of raw_input.size() + 1 entries:
// deleted whitespace and invalid bytes map to the current normalized offset,
// while each original character end maps to the normalized offset after it is
// processed. hard_boundaries contains normalized byte indices of canonical
// ASCII apostrophes.
struct NormalizedInput {
    std::string normalized_input;
    std::vector<size_t> normalized_to_raw;
    std::vector<size_t> raw_to_normalized;
    std::vector<size_t> hard_boundaries;
    uint32_t invalid_character_count = 0;
};

NormalizedInput NormalizeInput(const InputSnapshot& input);

} // namespace nian::input::analyzer

#endif // NIAN_INPUT_ANALYZER_NORMALIZATION_NORMALIZER_H_
