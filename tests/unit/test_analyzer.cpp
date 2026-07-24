// NianAnalyzer Phase 1 core contract tests.

#include "engine/nian_split.h"
#include "input/analyzer/analyzer.h"
#include "input/analyzer/adapters/legacy_split_adapter.h"
#include "input/analyzer/config.h"
#include "input/analyzer/fuzzy/fuzzy_expander.h"
#include "input/analyzer/normalization/normalizer.h"
#include "input/analyzer/resources.h"
#include "input/analyzer/segmentation/segmenter.h"
#include "input/analyzer/types.h"

#include <cassert>
#include <cstdio>
#include <future>
#include <string>
#include <type_traits>

namespace {

using namespace nian::input::analyzer;

void assert_segments_equal(const std::vector<std::string>& actual,
                           const std::vector<std::string>& expected) {
    assert(actual == expected);
}

} // namespace

void test_analyzer_types_and_defaults() {
    static_assert(std::is_same_v<NodeId, uint32_t>);
    static_assert(std::is_same_v<EdgeId, uint32_t>);
    static_assert(std::is_same_v<SyllableId, uint16_t>);
    static_assert(sizeof(AnalysisNode) == 8);

    const InputSnapshot snapshot{};
    assert(snapshot.raw_input.empty());
    assert(snapshot.cursor_position == 0);
    assert(snapshot.mode == InputMode::Pinyin);
    assert(snapshot.revision == 0);

    const AnalysisNode node{};
    assert(node.first_edge == 0);
    assert(node.edge_count == 0);
    assert(node.flags == 0);

    const AnalysisEdge edge{};
    assert(edge.to == 0);
    assert(edge.syllable == kInvalidSyllableId);
    assert(edge.source_syllable == kInvalidSyllableId);
    assert(edge.kind == AnalysisKind::Unknown);
    assert(edge.flags == kAnalysisNone);
    assert(edge.cost == 0.0f);
    assert(edge.added_cost == 0.0f);

    const AnalysisLattice lattice{};
    assert(lattice.nodes.empty());
    assert(lattice.edges.empty());
    printf("[  OK  ] analyzer_types_and_defaults\n");
}

void test_analyzer_config_defaults() {
    const AnalyzerConfig config{};
    assert(config.max_materialized_paths == 16);
    assert(config.segmentation_beam_width == 32);
    assert(config.max_edges_per_position == 16);
    assert(config.max_fuzzy_edges_per_exact_edge == 2);
    assert(config.max_fuzzy_edges_per_position == 8);
    assert(config.max_total_fuzzy_edges == 256);
    assert(config.max_analysis_cost == 8.0f);
    assert(config.incomplete_tail_cost == 0.5f);
    assert(config.fuzzy_base_cost == 0.75f);
    assert(config.enable_fuzzy);
    assert(config.enable_fuzzy_zh_z);
    assert(config.enable_fuzzy_ch_c);
    assert(config.enable_fuzzy_sh_s);
    assert(config.enable_fuzzy_l_n);
    assert(config.enable_fuzzy_f_h);
    assert(!config.enable_jianpin);
    assert(!config.enable_typo);
    assert(!config.enable_mixed_input);
    printf("[  OK  ] analyzer_config_defaults\n");
}

void test_analyzer_syllable_inventory() {
    const auto resources = CreateDefaultAnalyzerResources();
    const auto second_resources = CreateDefaultAnalyzerResources();
    const auto& inventory = resources->syllables();
    const auto& second_inventory = second_resources->syllables();
    const auto& legacy_syllables = resources->legacy_split().syllables();

    assert(inventory.size() == 417);
    assert(second_inventory.size() == inventory.size());
    for (size_t index = 0; index < legacy_syllables.size(); ++index) {
        const auto id = inventory.Find(legacy_syllables[index]);
        const auto second_id = second_inventory.Find(legacy_syllables[index]);
        assert(id.has_value());
        assert(second_id.has_value());
        assert(*id == static_cast<SyllableId>(index));
        assert(*second_id == *id);
    }

    const auto ni = inventory.Find("ni");
    const auto hao = inventory.Find("hao");
    const auto zhong = inventory.Find("zhong");
    assert(ni.has_value());
    assert(hao.has_value());
    assert(zhong.has_value());
    assert(!inventory.Find("xyz").has_value());
    assert(inventory.Resolve(*ni) == "ni");
    assert(inventory.Resolve(*hao) == "hao");
    assert(inventory.Resolve(*zhong) == "zhong");
    assert(inventory.Resolve(kInvalidSyllableId).empty());
    assert(inventory.Resolve(static_cast<SyllableId>(inventory.size())).empty());
    assert(inventory.IsPrefix("zho"));
    assert(!inventory.IsPrefix(""));
    assert(!inventory.IsPrefix("xyz"));
    printf("[  OK  ] analyzer_syllable_inventory\n");
}

void test_analyzer_legacy_split_parity() {
    const LegacySplitAdapter adapter;

    assert(adapter.syllables() == nian::engine::intact_pinyin_list());
    assert(adapter.is_complete("ni") ==
           (nian::engine::intact_pinyin_set().find("ni") != nian::engine::intact_pinyin_set().end()));
    assert(adapter.is_complete("xyz") ==
           (nian::engine::intact_pinyin_set().find("xyz") != nian::engine::intact_pinyin_set().end()));
    assert(adapter.is_prefix("zho") ==
           (nian::engine::prefix_pinyin_set().find("zho") != nian::engine::prefix_pinyin_set().end()));
    assert(adapter.is_prefix("xyz") ==
           (nian::engine::prefix_pinyin_set().find("xyz") != nian::engine::prefix_pinyin_set().end()));

    assert_segments_equal(adapter.best_path("nihao"), nian::engine::cut_min_segments("nihao", true));
    assert_segments_equal(adapter.best_path("nih", false), nian::engine::cut_min_segments("nih", false));
    assert(adapter.explicit_segments("ni'hao") == nian::engine::segment("ni'hao"));
    printf("[  OK  ] analyzer_legacy_split_parity\n");
}

void test_analyzer_normalizer_uses_native_offset_types() {
    static_assert(std::is_same_v<decltype(NormalizedInput{}.normalized_to_raw),
                                 std::vector<size_t>>);
    static_assert(std::is_same_v<decltype(NormalizedInput{}.raw_to_normalized),
                                 std::vector<size_t>>);
    static_assert(std::is_same_v<decltype(NormalizedInput{}.hard_boundaries),
                                 std::vector<size_t>>);
    printf("[  OK  ] analyzer_normalizer_uses_native_offset_types\n");
}

void test_analyzer_normalizer_ascii_lowercase() {
    const InputSnapshot input{"NiHao"};
    const auto normalized = NormalizeInput(input);

    assert(normalized.normalized_input == "nihao");
    assert(normalized.invalid_character_count == 0);
    printf("[  OK  ] analyzer_normalizer_ascii_lowercase\n");
}

void test_analyzer_normalizer_removes_whitespace_and_maps_boundaries() {
    const InputSnapshot input{" Ni Hao "};
    const auto normalized = NormalizeInput(input);

    assert(normalized.normalized_input == "nihao");
    assert(normalized.invalid_character_count == 0);
    assert(normalized.normalized_to_raw ==
           std::vector<size_t>({1, 2, 4, 5, 6, 8}));
    assert(normalized.raw_to_normalized ==
           std::vector<size_t>({0, 0, 1, 2, 2, 3, 4, 5, 5}));
    printf("[  OK  ] analyzer_normalizer_removes_whitespace_and_maps_boundaries\n");
}

void test_analyzer_normalizer_removes_unicode_whitespace() {
    const std::vector<std::string> whitespace_sequences = {
        "\x09", "\x0a", "\x0b", "\x0c", "\x0d", " ",
        u8"\u0085", u8"\u00a0", u8"\u1680", u8"\u2000", u8"\u2001",
        u8"\u2002", u8"\u2003", u8"\u2004", u8"\u2005", u8"\u2006",
        u8"\u2007", u8"\u2008", u8"\u2009", u8"\u200a", u8"\u2028",
        u8"\u2029", u8"\u202f", u8"\u205f", u8"\u3000"};

    for (const auto& whitespace : whitespace_sequences) {
        const std::string raw_input = "ni" + whitespace + "hao";
        const auto normalized = NormalizeInput(InputSnapshot{raw_input});

        assert(normalized.normalized_input == "nihao");
        assert(normalized.invalid_character_count == 0);
        assert(normalized.raw_to_normalized.size() == raw_input.size() + 1);
        assert(normalized.normalized_to_raw.size() == normalized.normalized_input.size() + 1);
        for (size_t offset = 2; offset <= 2 + whitespace.size(); ++offset) {
            assert(normalized.raw_to_normalized[offset] == 2);
        }
        assert(normalized.normalized_to_raw.back() == raw_input.size());
        assert(normalized.raw_to_normalized.back() == normalized.normalized_input.size());
    }

    const std::string leading_and_trailing = u8"\u2003Ni Hao\u3000";
    const auto normalized = NormalizeInput(InputSnapshot{leading_and_trailing});
    assert(normalized.normalized_input == "nihao");
    assert(normalized.invalid_character_count == 0);
    printf("[  OK  ] analyzer_normalizer_removes_unicode_whitespace\n");
}

void test_analyzer_normalizer_canonicalizes_apostrophe_variants() {
    const std::vector<std::string> inputs = {
        "ni'hao", u8"ni\u2018hao", u8"ni\u2019hao", u8"ni\u02bchao", u8"ni\uff07hao"};

    for (const auto& raw_input : inputs) {
        const InputSnapshot input{raw_input};
        const auto normalized = NormalizeInput(input);

        assert(normalized.normalized_input == "ni'hao");
        assert(normalized.hard_boundaries == std::vector<size_t>({2}));
        assert(normalized.invalid_character_count == 0);

        const size_t apostrophe_byte_count = raw_input.size() - 5;
        assert(normalized.normalized_to_raw[2] == 2);
        assert(normalized.normalized_to_raw[3] == 2 + apostrophe_byte_count);
        for (size_t raw_offset = 3; raw_offset < 2 + apostrophe_byte_count; ++raw_offset) {
            assert(normalized.raw_to_normalized[raw_offset] == 2);
        }
        assert(normalized.raw_to_normalized[2 + apostrophe_byte_count] == 3);
        assert(normalized.normalized_to_raw.back() == raw_input.size());
        assert(normalized.raw_to_normalized.back() == normalized.normalized_input.size());
    }
    printf("[  OK  ] analyzer_normalizer_canonicalizes_apostrophe_variants\n");
}

void test_analyzer_normalizer_drops_invalid_ascii() {
    const InputSnapshot input{"ni@hao"};
    const auto normalized = NormalizeInput(input);

    assert(normalized.normalized_input == "nihao");
    assert(normalized.invalid_character_count == 1);
    printf("[  OK  ] analyzer_normalizer_drops_invalid_ascii\n");
}

void test_analyzer_normalizer_counts_multibyte_invalid_once() {
    const InputSnapshot input{u8"ni\u4f60hao"};
    const auto normalized = NormalizeInput(input);

    assert(normalized.normalized_input == "nihao");
    assert(normalized.invalid_character_count == 1);
    assert(normalized.normalized_to_raw ==
           std::vector<size_t>({0, 1, 5, 6, 7, 8}));
    assert(normalized.raw_to_normalized ==
           std::vector<size_t>({0, 1, 2, 2, 2, 2, 3, 4, 5}));
    printf("[  OK  ] analyzer_normalizer_counts_multibyte_invalid_once\n");
}

void test_analyzer_normalizer_handles_malformed_utf8_sequences() {
    const std::vector<std::string> malformed_sequences = {
        std::string("\xc0\xaf", 2),
        std::string("\xed\xa0\x80", 3),
        std::string("\xf4\x90\x80\x80", 4),
        std::string("\xe2\x80", 2),
        std::string("\x80", 1)};

    for (const auto& malformed : malformed_sequences) {
        const std::string raw_input = "ni" + malformed + "hao";
        const auto normalized = NormalizeInput(InputSnapshot{raw_input});

        assert(normalized.normalized_input == "nihao");
        assert(normalized.invalid_character_count == 1);
        assert(normalized.raw_to_normalized.size() == raw_input.size() + 1);
        assert(normalized.normalized_to_raw.size() == normalized.normalized_input.size() + 1);
        for (size_t index = 1; index < normalized.raw_to_normalized.size(); ++index) {
            assert(normalized.raw_to_normalized[index - 1] <=
                   normalized.raw_to_normalized[index]);
        }
        for (size_t offset = 2; offset <= 2 + malformed.size(); ++offset) {
            assert(normalized.raw_to_normalized[offset] == 2);
        }
        assert(normalized.normalized_to_raw.back() == raw_input.size());
        assert(normalized.raw_to_normalized.back() == normalized.normalized_input.size());
    }
    printf("[  OK  ] analyzer_normalizer_handles_malformed_utf8_sequences\n");
}

void test_analyzer_normalizer_maps_unicode_apostrophe_boundaries() {
    const std::string raw_input = u8"ni\u2019hao";
    const InputSnapshot input{raw_input};
    const auto normalized = NormalizeInput(input);

    assert(normalized.normalized_to_raw ==
           std::vector<size_t>({0, 1, 2, 5, 6, 7, 8}));
    assert(normalized.raw_to_normalized ==
           std::vector<size_t>({0, 1, 2, 2, 2, 3, 4, 5, 6}));
    assert(normalized.normalized_to_raw[2] == 2);
    assert(normalized.raw_to_normalized[3] == 2);
    assert(normalized.raw_to_normalized[4] == 2);
    assert(normalized.normalized_to_raw.back() == raw_input.size());
    assert(normalized.raw_to_normalized.back() == normalized.normalized_input.size());
    printf("[  OK  ] analyzer_normalizer_maps_unicode_apostrophe_boundaries\n");
}

void test_analyzer_normalizer_empty_input() {
    const InputSnapshot input{};
    const auto normalized = NormalizeInput(input);

    assert(normalized.normalized_input.empty());
    assert(normalized.normalized_to_raw == std::vector<size_t>({0}));
    assert(normalized.raw_to_normalized == std::vector<size_t>({0}));
    assert(normalized.hard_boundaries.empty());
    assert(normalized.invalid_character_count == 0);
    printf("[  OK  ] analyzer_normalizer_empty_input\n");
}

void test_analyzer_normalizer_owns_its_result() {
    NormalizedInput normalized;
    {
        std::string raw_input = " Ni Hao ";
        const InputSnapshot input{raw_input};
        normalized = NormalizeInput(input);
        raw_input.assign("changed");
    }

    assert(normalized.normalized_input == "nihao");
    assert(normalized.normalized_to_raw ==
           std::vector<size_t>({1, 2, 4, 5, 6, 8}));
    assert(normalized.raw_to_normalized ==
           std::vector<size_t>({0, 0, 1, 2, 2, 3, 4, 5, 5}));
    printf("[  OK  ] analyzer_normalizer_owns_its_result\n");
}

void test_analyzer_simple_segmentation() {
    const auto resources = CreateDefaultAnalyzerResources();
    const auto normalized = NormalizeInput(InputSnapshot{"ni"});
    AnalyzerConfig config;
    AnalysisDiagnostics diagnostics;

    const auto lattice = BuildExactLattice(
        normalized, resources->syllables(), config, diagnostics);

    assert(lattice.nodes.size() == 3);
    assert(lattice.nodes[0].edge_count >= 1);
    const auto& edge = lattice.edges[lattice.nodes[0].first_edge];
    assert(edge.to == 2);
    assert(edge.span.normalized_begin == 0);
    assert(edge.span.normalized_end == 2);
    assert(resources->syllables().Resolve(edge.syllable) == "ni");
    assert(edge.kind == AnalysisKind::FullPinyin);
    assert((edge.flags & kAnalysisExact) != 0);
    assert(edge.cost == 0.0f);
    assert(diagnostics.exact_edge_count >= 1);
    printf("[  OK  ] analyzer_simple_segmentation\n");
}

void test_analyzer_multiple_paths() {
    const auto resources = CreateDefaultAnalyzerResources();
    const auto normalized = NormalizeInput(InputSnapshot{"xian"});
    AnalyzerConfig config;
    AnalysisDiagnostics diagnostics;

    const auto lattice = BuildExactLattice(
        normalized, resources->syllables(), config, diagnostics);
    const auto paths = MaterializeTopPaths(
        lattice,
        config.max_materialized_paths,
        config.segmentation_beam_width,
        config.max_analysis_cost,
        diagnostics);

    bool found_xian = false;
    bool found_xi_an = false;
    for (const auto& path : paths) {
        std::vector<std::string_view> syllables;
        for (const EdgeId edge_id : path.edges) {
            const auto& edge = lattice.edges[edge_id];
            if (edge.syllable != kInvalidSyllableId) {
                syllables.push_back(resources->syllables().Resolve(edge.syllable));
            }
        }
        found_xian = found_xian || syllables == std::vector<std::string_view>({"xian"});
        found_xi_an = found_xi_an ||
                      syllables == std::vector<std::string_view>({"xi", "an"});
    }

    assert(found_xian);
    assert(found_xi_an);
    assert(paths.size() <= config.max_materialized_paths);
    printf("[  OK  ] analyzer_multiple_paths\n");
}

void test_analyzer_invalid_tail() {
    const auto resources = CreateDefaultAnalyzerResources();
    const auto normalized = NormalizeInput(InputSnapshot{"nixz"});
    AnalyzerConfig config;
    AnalysisDiagnostics diagnostics;

    const auto lattice = BuildExactLattice(
        normalized, resources->syllables(), config, diagnostics);
    const auto paths = MaterializeTopPaths(
        lattice,
        config.max_materialized_paths,
        config.segmentation_beam_width,
        config.max_analysis_cost,
        diagnostics);

    assert(lattice.nodes.size() == normalized.normalized_input.size() + 1);
    assert(paths.empty());
    for (const auto& edge : lattice.edges) {
        assert(edge.kind != AnalysisKind::IncompletePinyin);
    }
    printf("[  OK  ] analyzer_invalid_tail\n");
}

void test_analyzer_incomplete_tail() {
    const auto resources = CreateDefaultAnalyzerResources();
    const auto normalized = NormalizeInput(InputSnapshot{"nih"});
    AnalyzerConfig config;
    AnalysisDiagnostics diagnostics;

    const auto lattice = BuildExactLattice(
        normalized, resources->syllables(), config, diagnostics);

    bool found_incomplete_h = false;
    for (const auto& edge : lattice.edges) {
        if (edge.span.normalized_begin == 2 &&
            edge.span.normalized_end == 3 &&
            edge.kind == AnalysisKind::IncompletePinyin) {
            found_incomplete_h = true;
            assert(edge.syllable == kInvalidSyllableId);
            assert(edge.cost == config.incomplete_tail_cost);
            assert((edge.flags & kAnalysisGenerated) != 0);
        }
    }
    assert(found_incomplete_h);
    printf("[  OK  ] analyzer_incomplete_tail\n");
}

void test_analyzer_apostrophe_hard_boundary() {
    const auto resources = CreateDefaultAnalyzerResources();
    const auto normalized = NormalizeInput(InputSnapshot{"xi'an"});
    AnalyzerConfig config;
    AnalysisDiagnostics diagnostics;

    const auto lattice = BuildExactLattice(
        normalized, resources->syllables(), config, diagnostics);

    bool found_separator = false;
    for (const auto& edge : lattice.edges) {
        if (edge.kind == AnalysisKind::Separator) {
            found_separator = true;
            assert(edge.span.normalized_begin == 2);
            assert(edge.span.normalized_end == 3);
            assert((edge.flags & kAnalysisExplicitBoundary) != 0);
            continue;
        }
        assert(!(edge.span.normalized_begin < 2 && edge.span.normalized_end > 2));
    }

    const auto paths = MaterializeTopPaths(
        lattice,
        config.max_materialized_paths,
        config.segmentation_beam_width,
        config.max_analysis_cost,
        diagnostics);
    assert(found_separator);
    assert(!paths.empty());
    printf("[  OK  ] analyzer_apostrophe_hard_boundary\n");
}

void test_analyzer_limits_prune_edges_and_paths() {
    const auto resources = CreateDefaultAnalyzerResources();

    AnalyzerConfig edge_config;
    edge_config.max_edges_per_position = 1;
    AnalysisDiagnostics edge_diagnostics;
    const auto xian = NormalizeInput(InputSnapshot{"xian"});
    const auto edge_limited = BuildExactLattice(
        xian, resources->syllables(), edge_config, edge_diagnostics);

    assert(edge_limited.nodes[0].edge_count == 1);
    const auto& retained = edge_limited.edges[edge_limited.nodes[0].first_edge];
    assert(resources->syllables().Resolve(retained.syllable) == "xian");
    assert(edge_diagnostics.pruned_edge_count > 0);

    std::string branching_input;
    for (size_t index = 0; index < 8; ++index) {
        branching_input += "xian";
    }
    AnalysisDiagnostics path_diagnostics;
    const auto branching = BuildExactLattice(
        NormalizeInput(InputSnapshot{branching_input}),
        resources->syllables(),
        AnalyzerConfig{},
        path_diagnostics);
    const auto paths = MaterializeTopPaths(
        branching,
        1000,
        1000,
        8.0f,
        path_diagnostics);

    assert(paths.size() == kMaxMaterializedSegmentationPaths);
    printf("[  OK  ] analyzer_limits_prune_edges_and_paths\n");
}

void test_analyzer_long_input_pruning() {
    const auto resources = CreateDefaultAnalyzerResources();
    const std::string input(kMaxSegmentationInputLength + 64, 'a');
    const auto normalized = NormalizeInput(InputSnapshot{input});
    AnalyzerConfig config;
    config.max_edges_per_position = 1;
    config.max_materialized_paths = 2;
    config.segmentation_beam_width = 2;
    AnalysisDiagnostics diagnostics;

    const auto lattice = BuildExactLattice(
        normalized, resources->syllables(), config, diagnostics);
    const auto paths = MaterializeTopPaths(
        lattice,
        config.max_materialized_paths,
        config.segmentation_beam_width,
        config.max_analysis_cost,
        diagnostics);

    assert(lattice.nodes.size() <= kMaxSegmentationInputLength + 1);
    for (const auto& node : lattice.nodes) {
        assert(node.edge_count <= config.max_edges_per_position);
    }
    assert(paths.size() <= config.max_materialized_paths);
    assert(diagnostics.pruned_edge_count > 0);
    printf("[  OK  ] analyzer_long_input_pruning\n");
}

void test_analyzer_empty_segmentation() {
    const auto resources = CreateDefaultAnalyzerResources();
    const auto normalized = NormalizeInput(InputSnapshot{});
    AnalyzerConfig config;
    AnalysisDiagnostics diagnostics;

    const auto lattice = BuildExactLattice(
        normalized, resources->syllables(), config, diagnostics);
    const auto paths = MaterializeTopPaths(
        lattice,
        config.max_materialized_paths,
        config.segmentation_beam_width,
        config.max_analysis_cost,
        diagnostics);

    assert(lattice.nodes.size() == 1);
    assert(lattice.edges.empty());
    assert(paths.empty());
    assert(diagnostics.exact_edge_count == 0);
    assert(diagnostics.pruned_edge_count == 0);
    printf("[  OK  ] analyzer_empty_segmentation\n");
}

void test_analyzer_fuzzy_exact_edges_unchanged() {
    const auto resources = CreateDefaultAnalyzerResources();
    const auto normalized = NormalizeInput(InputSnapshot{"zhongguo"});
    AnalyzerConfig config;
    AnalysisDiagnostics exact_diagnostics;
    const auto exact = BuildExactLattice(
        normalized, resources->syllables(), config, exact_diagnostics);
    AnalysisDiagnostics fuzzy_diagnostics;

    const auto expanded = AddFuzzyEdges(
        exact, resources->syllables(), config, fuzzy_diagnostics);

    assert(expanded.nodes.size() == exact.nodes.size());
    for (size_t node_index = 0; node_index < exact.nodes.size(); ++node_index) {
        const auto& exact_node = exact.nodes[node_index];
        const auto& expanded_node = expanded.nodes[node_index];
        size_t matched_exact_edges = 0;
        for (size_t expanded_offset = 0;
             expanded_offset < expanded_node.edge_count;
             ++expanded_offset) {
            const auto& expanded_edge =
                expanded.edges[expanded_node.first_edge + expanded_offset];
            if ((expanded_edge.flags & kAnalysisFuzzy) != 0) {
                continue;
            }
            assert(matched_exact_edges < exact_node.edge_count);
            const auto& exact_edge =
                exact.edges[exact_node.first_edge + matched_exact_edges];
            assert(expanded_edge.to == exact_edge.to);
            assert(expanded_edge.span.raw_begin == exact_edge.span.raw_begin);
            assert(expanded_edge.span.raw_end == exact_edge.span.raw_end);
            assert(expanded_edge.span.normalized_begin == exact_edge.span.normalized_begin);
            assert(expanded_edge.span.normalized_end == exact_edge.span.normalized_end);
            assert(expanded_edge.syllable == exact_edge.syllable);
            assert(expanded_edge.source_syllable == exact_edge.source_syllable);
            assert(expanded_edge.kind == exact_edge.kind);
            assert(expanded_edge.flags == exact_edge.flags);
            assert(expanded_edge.cost == exact_edge.cost);
            assert(expanded_edge.added_cost == exact_edge.added_cost);
            ++matched_exact_edges;
        }
        assert(matched_exact_edges == exact_node.edge_count);
    }
    assert(fuzzy_diagnostics.fuzzy_edge_count > 0);
    printf("[  OK  ] analyzer_fuzzy_exact_edges_unchanged\n");
}

void test_analyzer_fuzzy_zong_to_zhong() {
    const auto resources = CreateDefaultAnalyzerResources();
    const auto& inventory = resources->syllables();
    const auto source = inventory.Find("zong");
    const auto target = inventory.Find("zhong");
    assert(source.has_value());
    assert(target.has_value());

    AnalyzerConfig config;
    AnalysisDiagnostics diagnostics;
    const auto exact = BuildExactLattice(
        NormalizeInput(InputSnapshot{"zongguo"}), inventory, config, diagnostics);
    const auto expanded = AddFuzzyEdges(exact, inventory, config, diagnostics);

    bool found = false;
    for (const auto& edge : expanded.edges) {
        if ((edge.flags & kAnalysisFuzzy) != 0 &&
            edge.source_syllable == *source &&
            edge.syllable == *target) {
            found = true;
            assert(edge.span.normalized_begin == 0);
            assert(edge.span.normalized_end == 4);
            assert(edge.to == 4);
            assert(edge.added_cost == config.fuzzy_base_cost);
        }
    }
    assert(found);
    assert(diagnostics.fuzzy_edge_count > 0);
    printf("[  OK  ] analyzer_fuzzy_zong_to_zhong\n");
}

void test_analyzer_fuzzy_cost_prefers_exact() {
    const auto resources = CreateDefaultAnalyzerResources();
    const auto& inventory = resources->syllables();
    const auto zong = inventory.Find("zong");
    const auto zhong = inventory.Find("zhong");
    assert(zong.has_value());
    assert(zhong.has_value());

    AnalyzerConfig config;
    config.fuzzy_base_cost = 1.25f;
    AnalysisDiagnostics diagnostics;
    const auto exact = BuildExactLattice(
        NormalizeInput(InputSnapshot{"zong"}), inventory, config, diagnostics);
    const auto expanded = AddFuzzyEdges(exact, inventory, config, diagnostics);

    const AnalysisEdge* exact_edge = nullptr;
    const AnalysisEdge* fuzzy_edge = nullptr;
    for (const auto& edge : expanded.edges) {
        if (edge.span.normalized_begin != 0 || edge.span.normalized_end != 4) {
            continue;
        }
        if ((edge.flags & kAnalysisExact) != 0 && edge.syllable == *zong) {
            exact_edge = &edge;
        }
        if ((edge.flags & kAnalysisFuzzy) != 0 &&
            edge.source_syllable == *zong && edge.syllable == *zhong) {
            fuzzy_edge = &edge;
        }
    }

    assert(exact_edge != nullptr);
    assert(fuzzy_edge != nullptr);
    assert(fuzzy_edge->added_cost == config.fuzzy_base_cost);
    assert(fuzzy_edge->cost == exact_edge->cost + fuzzy_edge->added_cost);
    assert(fuzzy_edge->cost > exact_edge->cost);

    AnalyzerConfig zero_cost_config;
    zero_cost_config.fuzzy_base_cost = 0.0f;
    AnalysisDiagnostics zero_cost_diagnostics;
    const auto zero_cost_exact = BuildExactLattice(
        NormalizeInput(InputSnapshot{"zong"}),
        inventory,
        zero_cost_config,
        zero_cost_diagnostics);
    const auto zero_cost_expanded = AddFuzzyEdges(
        zero_cost_exact, inventory, zero_cost_config, zero_cost_diagnostics);
    bool found_zero_cost_fuzzy = false;
    for (const auto& edge : zero_cost_expanded.edges) {
        if ((edge.flags & kAnalysisFuzzy) != 0 &&
            edge.source_syllable == *zong && edge.syllable == *zhong) {
            found_zero_cost_fuzzy = true;
            assert(edge.added_cost == kMinimumFuzzyAddedCost);
            assert(edge.cost > 0.0f);
        }
    }
    assert(found_zero_cost_fuzzy);
    printf("[  OK  ] analyzer_fuzzy_cost_prefers_exact\n");
}

void test_analyzer_fuzzy_disabled() {
    const auto resources = CreateDefaultAnalyzerResources();
    AnalyzerConfig config;
    config.enable_fuzzy = false;
    AnalysisDiagnostics diagnostics;
    const auto exact = BuildExactLattice(
        NormalizeInput(InputSnapshot{"zongguo"}),
        resources->syllables(),
        config,
        diagnostics);
    const auto expanded = AddFuzzyEdges(
        exact, resources->syllables(), config, diagnostics);

    assert(expanded.nodes.size() == exact.nodes.size());
    assert(expanded.edges.size() == exact.edges.size());
    for (const auto& edge : expanded.edges) {
        assert((edge.flags & kAnalysisFuzzy) == 0);
    }
    assert(diagnostics.fuzzy_edge_count == 0);
    printf("[  OK  ] analyzer_fuzzy_disabled\n");
}

void test_analyzer_fuzzy_expansion_limits() {
    const auto resources = CreateDefaultAnalyzerResources();
    const auto& inventory = resources->syllables();

    AnalyzerConfig position_config;
    position_config.max_fuzzy_edges_per_exact_edge = 4;
    position_config.max_fuzzy_edges_per_position = 1;
    position_config.max_total_fuzzy_edges = 32;
    AnalysisDiagnostics position_diagnostics;
    const auto position_exact = BuildExactLattice(
        NormalizeInput(InputSnapshot{"san"}),
        inventory,
        position_config,
        position_diagnostics);
    const auto position_expanded = AddFuzzyEdges(
        position_exact, inventory, position_config, position_diagnostics);

    size_t fuzzy_at_zero = 0;
    const auto& first_node = position_expanded.nodes.front();
    for (size_t offset = 0; offset < first_node.edge_count; ++offset) {
        const auto& edge = position_expanded.edges[first_node.first_edge + offset];
        if ((edge.flags & kAnalysisFuzzy) != 0) {
            ++fuzzy_at_zero;
        }
    }
    assert(fuzzy_at_zero == position_config.max_fuzzy_edges_per_position);
    assert(position_diagnostics.pruned_edge_count > 0);

    AnalyzerConfig total_config;
    total_config.max_fuzzy_edges_per_exact_edge = 4;
    total_config.max_fuzzy_edges_per_position = 8;
    total_config.max_total_fuzzy_edges = 1;
    AnalysisDiagnostics total_diagnostics;
    const auto total_exact = BuildExactLattice(
        NormalizeInput(InputSnapshot{"silifa"}),
        inventory,
        total_config,
        total_diagnostics);
    const auto total_expanded = AddFuzzyEdges(
        total_exact, inventory, total_config, total_diagnostics);

    size_t fuzzy_total = 0;
    for (const auto& node : total_expanded.nodes) {
        size_t fuzzy_at_position = 0;
        for (size_t offset = 0; offset < node.edge_count; ++offset) {
            const auto& edge = total_expanded.edges[node.first_edge + offset];
            if ((edge.flags & kAnalysisFuzzy) != 0) {
                ++fuzzy_at_position;
                ++fuzzy_total;
            }
        }
        assert(fuzzy_at_position <= total_config.max_fuzzy_edges_per_position);
    }
    assert(fuzzy_total == total_config.max_total_fuzzy_edges);
    assert(total_diagnostics.fuzzy_edge_count == fuzzy_total);
    assert(total_diagnostics.pruned_edge_count > 0);
    printf("[  OK  ] analyzer_fuzzy_expansion_limits\n");
}


void test_analyzer_fuzzy_rule_configuration() {
    const auto resources = CreateDefaultAnalyzerResources();
    const auto& inventory = resources->syllables();

    const auto has_fuzzy_target = [&inventory](
                                      std::string_view input,
                                      std::string_view source_text,
                                      std::string_view target_text,
                                      const AnalyzerConfig& config) {
        const auto source = inventory.Find(source_text);
        const auto target = inventory.Find(target_text);
        assert(source.has_value());
        assert(target.has_value());
        AnalysisDiagnostics diagnostics;
        const auto exact = BuildExactLattice(
            NormalizeInput(InputSnapshot{input}), inventory, config, diagnostics);
        const auto expanded = AddFuzzyEdges(
            exact, inventory, config, diagnostics);
        for (const auto& edge : expanded.edges) {
            if ((edge.flags & kAnalysisFuzzy) != 0 &&
                edge.source_syllable == *source &&
                edge.syllable == *target) {
                return true;
            }
        }
        return false;
    };

    const AnalyzerConfig enabled;
    assert(has_fuzzy_target("zong", "zong", "zhong", enabled));
    assert(has_fuzzy_target("cong", "cong", "chong", enabled));
    assert(has_fuzzy_target("sang", "sang", "shang", enabled));
    assert(has_fuzzy_target("li", "li", "ni", enabled));
    assert(has_fuzzy_target("fa", "fa", "ha", enabled));
    assert(!has_fuzzy_target("sang", "sang", "san", enabled));

    AnalyzerConfig disabled_rule = enabled;
    disabled_rule.enable_fuzzy_sh_s = false;
    assert(!has_fuzzy_target("sang", "sang", "shang", disabled_rule));
    assert(has_fuzzy_target("zong", "zong", "zhong", disabled_rule));
    printf("[  OK  ] analyzer_fuzzy_rule_configuration\n");
}

void test_analyzer_fuzzy_apostrophe_boundary() {
    const auto resources = CreateDefaultAnalyzerResources();
    const auto& inventory = resources->syllables();
    const auto zong = inventory.Find("zong");
    const auto zhong = inventory.Find("zhong");
    assert(zong.has_value());
    assert(zhong.has_value());

    AnalyzerConfig config;
    AnalysisDiagnostics diagnostics;
    const auto exact = BuildExactLattice(
        NormalizeInput(InputSnapshot{"zong'guo"}), inventory, config, diagnostics);
    const auto expanded = AddFuzzyEdges(exact, inventory, config, diagnostics);

    bool found_separator = false;
    bool found_fuzzy_zhong = false;
    for (const auto& edge : expanded.edges) {
        if (edge.kind == AnalysisKind::Separator) {
            found_separator = true;
            assert((edge.flags & kAnalysisFuzzy) == 0);
            assert(edge.span.normalized_begin == 4);
            assert(edge.span.normalized_end == 5);
            continue;
        }
        assert(!(edge.span.normalized_begin < 4 && edge.span.normalized_end > 4));
        if ((edge.flags & kAnalysisFuzzy) != 0 &&
            edge.source_syllable == *zong && edge.syllable == *zhong) {
            found_fuzzy_zhong = true;
            assert(edge.span.normalized_begin == 0);
            assert(edge.span.normalized_end == 4);
        }
    }
    assert(found_separator);
    assert(found_fuzzy_zhong);
    printf("[  OK  ] analyzer_fuzzy_apostrophe_boundary\n");
}
void test_analyzer_pipeline_nihao() {
    const auto resources = CreateDefaultAnalyzerResources();
    const NianAnalyzer analyzer(resources);
    const auto result = analyzer.Analyze(InputSnapshot{"NI Hao"});

    assert(&analyzer.resources() == resources.get());
    assert(result.resources == resources);
    assert(result.normalized_input == "nihao");
    assert(result.normalized_to_raw.size() == result.normalized_input.size() + 1);
    assert(result.raw_to_normalized.size() == std::string_view("NI Hao").size() + 1);
    assert(result.hard_boundaries.empty());
    assert(result.lattice.nodes.size() == result.normalized_input.size() + 1);
    assert(!result.top_paths.empty());
    assert(result.top_paths.size() <= AnalyzerConfig{}.max_materialized_paths);
    assert(result.diagnostics.exact_edge_count > 0);
    assert(result.diagnostics.fuzzy_edge_count > 0);
    assert(result.diagnostics.invalid_character_count == 0);
    assert(result.fully_recognized);
    assert(!result.has_incomplete_tail);

    bool found_ni = false;
    bool found_hao = false;
    for (const auto& edge : result.lattice.edges) {
        if ((edge.flags & kAnalysisExact) == 0) {
            continue;
        }
        const auto text = resources->syllables().Resolve(edge.syllable);
        found_ni = found_ni ||
                   (text == "ni" && edge.span.normalized_begin == 0 &&
                    edge.span.normalized_end == 2);
        found_hao = found_hao ||
                    (text == "hao" && edge.span.normalized_begin == 2 &&
                     edge.span.normalized_end == 5);
    }
    assert(found_ni);
    assert(found_hao);
    printf("[  OK  ] analyzer_pipeline_nihao\n");
}

void test_analyzer_pipeline_zhongguo_exact() {
    const auto resources = CreateDefaultAnalyzerResources();
    const NianAnalyzer analyzer(resources);
    const auto result = analyzer.Analyze(InputSnapshot{"zhongguo"});

    const auto zhong = resources->syllables().Find("zhong");
    const auto guo = resources->syllables().Find("guo");
    assert(zhong.has_value());
    assert(guo.has_value());

    bool found_zhong = false;
    bool found_guo = false;
    for (const auto& edge : result.lattice.edges) {
        if ((edge.flags & kAnalysisExact) == 0) {
            continue;
        }
        found_zhong = found_zhong ||
                      (edge.syllable == *zhong && edge.cost == 0.0f &&
                       edge.span.normalized_begin == 0 &&
                       edge.span.normalized_end == 5);
        found_guo = found_guo ||
                    (edge.syllable == *guo && edge.cost == 0.0f &&
                     edge.span.normalized_begin == 5 &&
                     edge.span.normalized_end == 8);
    }
    assert(found_zhong);
    assert(found_guo);
    assert(result.fully_recognized);
    assert(!result.top_paths.empty());
    printf("[  OK  ] analyzer_pipeline_zhongguo_exact\n");
}

void test_analyzer_pipeline_fuzzy_zongguo() {
    const auto resources = CreateDefaultAnalyzerResources();
    const NianAnalyzer analyzer(resources);
    const auto result = analyzer.Analyze(InputSnapshot{"zongguo"});

    const auto zong = resources->syllables().Find("zong");
    const auto zhong = resources->syllables().Find("zhong");
    assert(zong.has_value());
    assert(zhong.has_value());

    bool found_exact_zong = false;
    bool found_fuzzy_zhong = false;
    for (const auto& edge : result.lattice.edges) {
        if (edge.span.normalized_begin != 0 || edge.span.normalized_end != 4) {
            continue;
        }
        if (edge.syllable == *zong && (edge.flags & kAnalysisExact) != 0) {
            found_exact_zong = true;
            assert(edge.cost == 0.0f);
        }
        if (edge.syllable == *zhong && (edge.flags & kAnalysisFuzzy) != 0) {
            found_fuzzy_zhong = true;
            assert(edge.source_syllable == *zong);
            assert(edge.added_cost > 0.0f);
            assert(edge.cost > 0.0f);
        }
    }
    assert(found_exact_zong);
    assert(found_fuzzy_zhong);
    assert(result.diagnostics.fuzzy_edge_count > 0);
    assert(result.fully_recognized);
    assert(!result.top_paths.empty());
    assert(result.top_paths.front().total_cost == 0.0f);

    AnalyzerConfig exact_only_config;
    exact_only_config.enable_fuzzy = false;
    const auto exact_only = analyzer.Analyze(
        InputSnapshot{"zongguo"}, exact_only_config);
    assert(exact_only.diagnostics.fuzzy_edge_count == 0);
    for (const auto& edge : exact_only.lattice.edges) {
        assert((edge.flags & kAnalysisFuzzy) == 0);
    }
    assert(exact_only.fully_recognized);
    printf("[  OK  ] analyzer_pipeline_fuzzy_zongguo\n");
}

void test_analyzer_pipeline_apostrophe_xian() {
    const auto resources = CreateDefaultAnalyzerResources();
    const NianAnalyzer analyzer(resources);
    const auto result = analyzer.Analyze(InputSnapshot{"xi'an"});

    assert(result.normalized_input == "xi'an");
    assert(result.hard_boundaries == std::vector<size_t>{2});
    assert(result.fully_recognized);
    assert(!result.top_paths.empty());

    bool found_separator = false;
    for (const auto& edge : result.lattice.edges) {
        assert(!(edge.span.normalized_begin < 2 && edge.span.normalized_end > 2));
        if (edge.kind == AnalysisKind::Separator) {
            found_separator = true;
            assert(edge.span.normalized_begin == 2);
            assert(edge.span.normalized_end == 3);
            assert((edge.flags & kAnalysisExplicitBoundary) != 0);
            assert((edge.flags & kAnalysisFuzzy) == 0);
        }
    }
    assert(found_separator);
    printf("[  OK  ] analyzer_pipeline_apostrophe_xian\n");
}

void test_analyzer_pipeline_invalid_utf8_owns_result() {
    const auto resources = CreateDefaultAnalyzerResources();
    const NianAnalyzer analyzer(resources);

    const auto result = [&analyzer]() {
        std::string raw = "ni";
        raw.push_back(static_cast<char>(0xFF));
        raw += "hao";
        return analyzer.Analyze(InputSnapshot{raw});
    }();

    assert(result.normalized_input == "nihao");
    assert(result.normalized_to_raw.size() == result.normalized_input.size() + 1);
    assert(result.raw_to_normalized.size() == 7);
    assert(result.diagnostics.invalid_character_count == 1);
    assert(result.fully_recognized);
    assert(!result.top_paths.empty());
    assert(result.resources == resources);
    printf("[  OK  ] analyzer_pipeline_invalid_utf8_owns_result\n");
}

void test_analyzer_pipeline_long_input_pruning() {
    const auto resources = CreateDefaultAnalyzerResources();
    const NianAnalyzer analyzer(resources);
    std::string input;
    for (size_t index = 0; index < 80; ++index) {
        input += "xian";
    }

    AnalyzerConfig config;
    config.max_edges_per_position = 1;
    config.max_materialized_paths = 2;
    config.segmentation_beam_width = 2;
    config.max_fuzzy_edges_per_position = 1;
    config.max_total_fuzzy_edges = 4;
    const auto result = analyzer.Analyze(InputSnapshot{input}, config);

    assert(result.normalized_input == input);
    assert(result.lattice.nodes.size() <= kMaxSegmentationInputLength + 1);
    for (const auto& node : result.lattice.nodes) {
        assert(node.edge_count <=
               config.max_edges_per_position + config.max_fuzzy_edges_per_position);
    }
    assert(result.top_paths.size() <= config.max_materialized_paths);
    assert(result.diagnostics.fuzzy_edge_count <= config.max_total_fuzzy_edges);
    assert(result.diagnostics.pruned_edge_count > 0);
    assert(!result.fully_recognized);
    printf("[  OK  ] analyzer_pipeline_long_input_pruning\n");
}

void test_analyzer_pipeline_empty_and_concurrent() {
    const auto resources = CreateDefaultAnalyzerResources();
    const NianAnalyzer analyzer(resources);

    const auto empty = analyzer.Analyze(InputSnapshot{});
    assert(empty.normalized_input.empty());
    assert(empty.normalized_to_raw == std::vector<size_t>{0});
    assert(empty.raw_to_normalized == std::vector<size_t>{0});
    assert(empty.lattice.nodes.size() == 1);
    assert(empty.lattice.edges.empty());
    assert(empty.top_paths.empty());
    assert(!empty.fully_recognized);
    assert(!empty.has_incomplete_tail);

    auto nihao_future = std::async(std::launch::async, [&analyzer]() {
        return analyzer.Analyze(InputSnapshot{"nihao"});
    });
    auto zongguo_future = std::async(std::launch::async, [&analyzer]() {
        return analyzer.Analyze(InputSnapshot{"zongguo"});
    });
    const auto nihao = nihao_future.get();
    const auto zongguo = zongguo_future.get();
    assert(nihao.normalized_input == "nihao");
    assert(zongguo.normalized_input == "zongguo");
    assert(nihao.fully_recognized);
    assert(zongguo.fully_recognized);
    assert(nihao.resources == resources);
    assert(zongguo.resources == resources);

    const auto incomplete = analyzer.Analyze(InputSnapshot{"zho"});
    assert(!incomplete.fully_recognized);
    assert(incomplete.has_incomplete_tail);
    assert(!incomplete.top_paths.empty());
    printf("[  OK  ] analyzer_pipeline_empty_and_concurrent\n");
}
