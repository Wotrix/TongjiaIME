#ifndef NIAN_INPUT_ANALYZER_TYPES_H_
#define NIAN_INPUT_ANALYZER_TYPES_H_

#include <cstddef>
#include <cstdint>
#include <limits>
#include <memory>
#include <string>
#include <string_view>
#include <vector>

namespace nian::input::analyzer {

class AnalyzerResources;

using NodeId = uint32_t;
using EdgeId = uint32_t;
using SyllableId = uint16_t;

inline constexpr SyllableId kInvalidSyllableId =
    std::numeric_limits<SyllableId>::max();

enum class InputMode : uint8_t {
    Pinyin,
    Mixed,
};

struct InputSnapshot {
    std::string_view raw_input;
    size_t cursor_position = 0;
    InputMode mode = InputMode::Pinyin;
    uint64_t revision = 0;
};

struct InputSpan {
    uint32_t raw_begin = 0;
    uint32_t raw_end = 0;
    uint32_t normalized_begin = 0;
    uint32_t normalized_end = 0;
};

enum class AnalysisKind : uint8_t {
    FullPinyin,
    IncompletePinyin,
    Jianpin,
    Literal,
    Number,
    Separator,
    Unknown,
};

enum AnalysisFlag : uint16_t {
    kAnalysisNone = 0,
    kAnalysisExact = 1u << 0,
    kAnalysisFuzzy = 1u << 1,
    kAnalysisTypoCorrected = 1u << 2,
    kAnalysisExplicitBoundary = 1u << 3,
    kAnalysisGenerated = 1u << 4,
};

struct AnalysisNode {
    uint32_t first_edge = 0;
    uint16_t edge_count = 0;
    uint16_t flags = 0;
};

struct AnalysisEdge {
    NodeId to = 0;
    InputSpan span;
    // Target syllable consumed by downstream analysis. For fuzzy edges,
    // source_syllable records the exact pronunciation being decorated.
    SyllableId syllable = kInvalidSyllableId;
    SyllableId source_syllable = kInvalidSyllableId;
    AnalysisKind kind = AnalysisKind::Unknown;
    uint16_t flags = kAnalysisNone;
    float cost = 0.0f;
    // Increment contributed by this decoration; zero for exact edges.
    float added_cost = 0.0f;
};

struct AnalysisLattice {
    std::vector<AnalysisNode> nodes;
    std::vector<AnalysisEdge> edges;
};

struct AnalysisPath {
    std::vector<EdgeId> edges;
    float total_cost = 0.0f;
};

struct AnalysisDiagnostics {
    uint32_t exact_edge_count = 0;
    uint32_t fuzzy_edge_count = 0;
    uint32_t pruned_edge_count = 0;
    uint32_t invalid_character_count = 0;
    bool cache_prefix_reused = false;
};

struct AnalysisResult {
    std::shared_ptr<const AnalyzerResources> resources;
    std::string normalized_input;
    std::vector<size_t> normalized_to_raw;
    std::vector<size_t> raw_to_normalized;
    std::vector<size_t> hard_boundaries;
    AnalysisLattice lattice;
    std::vector<AnalysisPath> top_paths;
    AnalysisDiagnostics diagnostics;
    bool fully_recognized = false;
    bool has_incomplete_tail = false;
};

} // namespace nian::input::analyzer

#endif // NIAN_INPUT_ANALYZER_TYPES_H_
