#ifndef NIAN_INPUT_ANALYZER_CONFIG_H_
#define NIAN_INPUT_ANALYZER_CONFIG_H_

#include <cstddef>

namespace nian::input::analyzer {

struct AnalyzerConfig {
    size_t max_materialized_paths = 16;
    size_t segmentation_beam_width = 32;
    size_t max_edges_per_position = 16;
    size_t max_fuzzy_edges_per_exact_edge = 2;
    float max_analysis_cost = 8.0f;
    float incomplete_tail_cost = 0.5f;
    float fuzzy_base_cost = 0.75f;
    bool enable_fuzzy = true;
    bool enable_jianpin = false;
    bool enable_typo = false;
    bool enable_mixed_input = false;
};

} // namespace nian::input::analyzer

#endif // NIAN_INPUT_ANALYZER_CONFIG_H_
