// NianAnalyzer Phase 1 core contract tests.

#include "engine/nian_split.h"
#include "input/analyzer/adapters/legacy_split_adapter.h"
#include "input/analyzer/config.h"
#include "input/analyzer/normalization/normalizer.h"
#include "input/analyzer/resources.h"
#include "input/analyzer/types.h"

#include <cassert>
#include <cstdio>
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
    assert(edge.kind == AnalysisKind::Unknown);
    assert(edge.flags == kAnalysisNone);
    assert(edge.cost == 0.0f);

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
    assert(config.max_analysis_cost == 8.0f);
    assert(config.incomplete_tail_cost == 0.5f);
    assert(config.fuzzy_base_cost == 0.75f);
    assert(config.enable_fuzzy);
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
