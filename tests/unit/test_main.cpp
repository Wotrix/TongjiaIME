// nian-ime-core/tests/unit/test_main.cpp
// Main test entry point

#include <cstdio>
#include <cstdlib>
#include <cstring>

struct TestEntry {
    void (*func)();
    const char* name;
};

static TestEntry g_tests[256];
static int g_test_count = 0;

void register_test(void (*func)(), const char* name) {
    if (g_test_count < 256) {
        g_tests[g_test_count].func = func;
        g_tests[g_test_count].name = name;
        ++g_test_count;
    }
}

// Forward declarations - pinyin segmenter tests
void test_segmenter_basic();
void test_segmenter_single_syllable();
void test_segmenter_longer_input();
void test_segmenter_greedy_vs_dp();
void test_segmenter_is_complete();
void test_segmenter_multi_segment();
void test_intact_pinyin_set();
void test_intact_pinyin_count();

// Inline preedit tests
void test_inline_basic();
void test_inline_backspace();
void test_inline_escape();
void test_inline_select_candidate();
void test_inline_space_commit();
void test_inline_empty_after_commit();

// Dictionary tests
void test_memory_dict_exact_match();
void test_memory_dict_prefix_match();
void test_memory_dict_sort_by_frequency();
void test_memory_dict_no_match();
void test_memory_dict_limit();
void test_embedded_dict_real_data();
void test_legacy_static_dictionary_adapter();

// Decoder tests
void test_dag_basic();
void test_dag_has_path();
void test_viterbi_basic();
void test_decoder_basic();
void test_decoder_long_sentence();
void test_decoder_multiple_candidates();
void test_decoder_empty();

// Candidate ranker tests
void test_ranker_frequency_ordering();
void test_ranker_complete_word_preference();
void test_ranker_stable_sorting();
void test_ranker_decoder_integration_zhongguo();
void test_ranker_decoder_integration_complete_word();

// Unified ranker tests
void test_ranking_feature_clamp_and_sanitize();
void test_ranking_config_clamp_and_sanitize();
void test_unified_ranker_positive_weighted_sum();
void test_unified_ranker_weight_switch_reverses_ordering();
void test_unified_ranker_sanitizes_invalid_values();
void test_feature_extractor_default_language_model_is_zero();
void test_feature_extractor_language_model_provider_is_positive_and_bounded();
void test_unified_candidate_ranker_preserves_default_ordering();
void test_unified_candidate_ranker_user_learning_boosts_only_injected_dictionary();
void test_unified_candidate_ranker_default_lm_weight_without_provider_changes_nothing();
void test_unified_expression_score_and_history_change_expression_order();
void test_unified_expression_ranking_does_not_change_normal_candidate_scores();
void test_unified_expression_equal_scores_preserve_provider_order();

// User dictionary tests
void test_userdict_new_word_learning();
void test_userdict_repeated_learning();
void test_userdict_repeated_selection_improves_ranking();
void test_userdict_ranker_integration();
void test_userdict_empty_does_not_change_ranking();
void test_userdict_bonus_requires_injection();
void test_userdict_rejects_invalid_learning();
void test_userdict_bonus_is_bounded_and_nonnegative();

// User dictionary persistence tests
void test_userdict_constructor_auto_load();
void test_userdict_missing_file_success();
void test_userdict_empty_file_success();
void test_userdict_corrupted_lines_are_skipped();
void test_userdict_save_and_reload();
void test_userdict_atomic_save_preserves_existing_file();
void test_userdict_rejects_unserializable_fields();
void test_userdict_load_failure_is_observable_and_preserves_memory();
void test_memory_storage_save_load_snapshot();
void test_memory_storage_user_dictionary_learn_load_save();
void test_file_storage_persistence_restore();
void test_userdict_storage_constructor_api_and_ranker_restore();

// Pinyin splitter tests
void test_normalize_basic();
void test_trie_basic();
void test_splitter_nihao();
void test_splitter_xian();
void test_fuzzy_basic();
void test_splitter_empty();
void test_splitter_long();
void test_splitter_apostrophe();
void test_inline_space_commit();
void test_inline_empty_after_commit();

// Unicode tests
void test_utf8_length_ascii();
void test_utf8_length_chinese();
void test_utf8_length_mixed();
void test_utf8_length_empty();
void test_fnv1a32_consistency();
void test_fnv1a32_different();

// Pinyin engine tests
void test_pinyin_engine_basic_input();
void test_pinyin_engine_backspace();
void test_pinyin_engine_clear();

// Nine-key tests
void test_ninekey_nihao();
void test_ninekey_invalid_digits();
void test_ninekey_empty_input();
void test_ninekey_no_match();
void test_ninekey_limit();
void test_ninekey_zhongguo();
// Voice state machine tests
void test_voice_state_idle_to_recording();
void test_voice_state_full_flow();
void test_voice_state_cancel();
void test_voice_state_reset();

// C API tests
void test_c_api_create_engine();
void test_c_api_create_session();
void test_c_api_handle_key();
void test_c_api_null_param();
void test_c_api_commit_candidate();
void test_session_generates_pipeline_candidates();
void test_session_commits_selected_pipeline_candidate();

// Analyzer core tests
void test_analyzer_types_and_defaults();
void test_analyzer_config_defaults();
void test_analyzer_syllable_inventory();
void test_analyzer_legacy_split_parity();
void test_analyzer_normalizer_uses_native_offset_types();
void test_analyzer_normalizer_ascii_lowercase();
void test_analyzer_normalizer_removes_whitespace_and_maps_boundaries();
void test_analyzer_normalizer_removes_unicode_whitespace();
void test_analyzer_normalizer_canonicalizes_apostrophe_variants();
void test_analyzer_normalizer_drops_invalid_ascii();
void test_analyzer_normalizer_counts_multibyte_invalid_once();
void test_analyzer_normalizer_handles_malformed_utf8_sequences();
void test_analyzer_normalizer_maps_unicode_apostrophe_boundaries();
void test_analyzer_normalizer_empty_input();
void test_analyzer_normalizer_owns_its_result();
void test_analyzer_simple_segmentation();
void test_analyzer_multiple_paths();
void test_analyzer_invalid_tail();
void test_analyzer_incomplete_tail();
void test_analyzer_apostrophe_hard_boundary();
void test_analyzer_limits_prune_edges_and_paths();
void test_analyzer_long_input_pruning();
void test_analyzer_empty_segmentation();
void test_analyzer_fuzzy_exact_edges_unchanged();
void test_analyzer_fuzzy_zong_to_zhong();
void test_analyzer_fuzzy_cost_prefers_exact();
void test_analyzer_fuzzy_disabled();
void test_analyzer_fuzzy_expansion_limits();
void test_analyzer_fuzzy_rule_configuration();
void test_analyzer_fuzzy_apostrophe_boundary();
void test_analyzer_pipeline_nihao();
void test_analyzer_pipeline_zhongguo_exact();
void test_analyzer_pipeline_fuzzy_zongguo();
void test_analyzer_pipeline_apostrophe_xian();
void test_analyzer_pipeline_invalid_utf8_owns_result();
void test_analyzer_pipeline_long_input_pruning();
void test_analyzer_pipeline_empty_and_concurrent();

// Analyzer candidate generation tests
void test_candidate_generator_nihao_span_lookup();
void test_candidate_generator_zhongguo();
void test_candidate_generator_multiple_candidates();
void test_candidate_generator_unknown_pinyin();
void test_candidate_generator_frequency_ordering();
void test_candidate_generator_deterministic_tie();
void test_candidate_generator_fuzzy_cost();
void test_candidate_generator_long_input_pruning();

// Runtime candidate pipeline tests
void test_candidate_pipeline_nihao();

// Analyzer candidate pipeline / decoder adapter integration tests
void test_decoder_integration_nihao_pipeline();
void test_decoder_integration_zhongguo_pipeline();
void test_decoder_integration_multi_span_combination();
void test_decoder_integration_multiple_candidate_ranking();
void test_decoder_integration_fuzzy_candidate();
void test_decoder_integration_top_k();
void test_decoder_integration_deterministic();
void test_decoder_integration_empty_input();
void test_decoder_integration_unknown_input();


// Lexicon tests
void test_word_entry_create();
void test_word_entry_full_pinyin();
void test_word_entry_equality();
void test_lex_trie_insert_exact();
void test_lex_trie_search_no_match();
void test_lex_trie_prefix_search();
void test_lex_trie_multiple_entries_same_key();
void test_lex_trie_entry_count();
void test_loader_basic();
void test_loader_nihao_exists();
void test_loader_zhongguo_exists();
void test_lexicon_dict_search_exact();
void test_lexicon_dict_search_prefix();
void test_lexicon_dict_from_loader();
void test_lexicon_dict_open_loads_text_file();
void test_decoder_with_lexicon_nihao();
void test_decoder_with_lexicon_zhongguo();
void test_decoder_with_lexicon_women();
void test_decoder_with_lexicon_multi_path();
void test_decoder_with_lexicon_ninhao();

// Production ndict runtime tests
void test_ndict_static_dictionary_exact_and_prefix();
void test_ndict_static_dictionary_jianpin_lookup();
void test_ndict_rejects_corrupted_header();
void test_ndict_candidate_pipeline_uses_static_dictionary();
void test_ndict_composite_dictionary_deduplicates();
void test_ndict_engine_uses_static_dictionary();

// Ranker v2 tests (ranker_v2_test.cpp)
void test_ranker_config_defaults();
void test_ranker_config_custom_weights();
void test_score_feature_total_matches_components();
void test_high_frequency_ranked_first();
void test_ngram_changes_ranking();
void test_length_penalty_multi_segment();
void test_ranker_config_is_ranking_weights();

// Candidate category compatibility tests (ranker_category_test.cpp)
void test_category_default_weights_exist();
void test_category_total_uses_cached_final_score();
void test_category_default_tag_is_common();
void test_category_tag_can_be_brand();
void test_category_score_zero_for_common_uses_cached_final_score();
void test_category_ranking_weights_configurable();
void test_category_rank_config_api_compatibility();

// Language intelligence tests
void test_ngram_loader_and_queries();
void test_ngram_loader_rejects_invalid_version_and_crc();
void test_ngram_builder_runtime_compatibility();
void test_ngram_backoff();
void test_ranker_language_model_ordering();
int main(int argc, char* argv[]) {
    printf("=== NianIME Core Tests ===\n\n");

    // Pinyin segmenter tests
    register_test(test_segmenter_basic, "segmenter_basic");
    register_test(test_segmenter_single_syllable, "segmenter_single_syllable");
    register_test(test_segmenter_longer_input, "segmenter_longer_input");
    register_test(test_segmenter_greedy_vs_dp, "segmenter_greedy_vs_dp");
    register_test(test_segmenter_is_complete, "segmenter_is_complete");
    register_test(test_segmenter_multi_segment, "segmenter_multi_segment");
    register_test(test_intact_pinyin_set, "intact_pinyin_set");
    register_test(test_intact_pinyin_count, "intact_pinyin_count");

    // Inline preedit tests
    register_test(test_inline_basic, "inline_basic");
    register_test(test_inline_backspace, "inline_backspace");
    register_test(test_inline_escape, "inline_escape");
    register_test(test_inline_select_candidate, "inline_select_candidate");
    register_test(test_inline_space_commit, "inline_space_commit");
    register_test(test_inline_empty_after_commit, "inline_empty_after_commit");

    // Unicode tests
    register_test(test_utf8_length_ascii, "utf8_length_ascii");
    register_test(test_utf8_length_chinese, "utf8_length_chinese");
    register_test(test_utf8_length_mixed, "utf8_length_mixed");
    register_test(test_utf8_length_empty, "utf8_length_empty");
    register_test(test_fnv1a32_consistency, "fnv1a32_consistency");
    register_test(test_fnv1a32_different, "fnv1a32_different");

    // Pinyin engine tests
    register_test(test_pinyin_engine_basic_input, "pinyin_engine_basic_input");
    register_test(test_pinyin_engine_backspace, "pinyin_engine_backspace");
    register_test(test_pinyin_engine_clear, "pinyin_engine_clear");

    // Nine-key tests
void test_ninekey_nihao();
void test_ninekey_invalid_digits();
void test_ninekey_empty_input();
void test_ninekey_no_match();
void test_ninekey_limit();
void test_ninekey_zhongguo();
// Voice state machine tests
    register_test(test_voice_state_idle_to_recording, "voice_state_idle_to_recording");
    register_test(test_voice_state_full_flow, "voice_state_full_flow");
    register_test(test_voice_state_cancel, "voice_state_cancel");
    register_test(test_voice_state_reset, "voice_state_reset");

    // C API tests
    register_test(test_c_api_create_engine, "c_api_create_engine");
    register_test(test_c_api_create_session, "c_api_create_session");
    register_test(test_c_api_handle_key, "c_api_handle_key");
    register_test(test_c_api_null_param, "c_api_null_param");
    register_test(test_c_api_commit_candidate, "c_api_commit_candidate");
    register_test(test_session_generates_pipeline_candidates,
                  "session_generates_pipeline_candidates");
    register_test(test_session_commits_selected_pipeline_candidate,
                  "session_commits_selected_pipeline_candidate");

    // Analyzer core tests
    register_test(test_analyzer_types_and_defaults, "analyzer_types_and_defaults");
    register_test(test_analyzer_config_defaults, "analyzer_config_defaults");
    register_test(test_analyzer_syllable_inventory, "analyzer_syllable_inventory");
    register_test(test_analyzer_legacy_split_parity, "analyzer_legacy_split_parity");
    register_test(test_analyzer_normalizer_uses_native_offset_types,
                  "analyzer_normalizer_uses_native_offset_types");
    register_test(test_analyzer_normalizer_ascii_lowercase, "analyzer_normalizer_ascii_lowercase");
    register_test(test_analyzer_normalizer_removes_whitespace_and_maps_boundaries,
                  "analyzer_normalizer_removes_whitespace_and_maps_boundaries");
    register_test(test_analyzer_normalizer_removes_unicode_whitespace,
                  "analyzer_normalizer_removes_unicode_whitespace");
    register_test(test_analyzer_normalizer_canonicalizes_apostrophe_variants,
                  "analyzer_normalizer_canonicalizes_apostrophe_variants");
    register_test(test_analyzer_normalizer_drops_invalid_ascii,
                  "analyzer_normalizer_drops_invalid_ascii");
    register_test(test_analyzer_normalizer_counts_multibyte_invalid_once,
                  "analyzer_normalizer_counts_multibyte_invalid_once");
    register_test(test_analyzer_normalizer_handles_malformed_utf8_sequences,
                  "analyzer_normalizer_handles_malformed_utf8_sequences");
    register_test(test_analyzer_normalizer_maps_unicode_apostrophe_boundaries,
                  "analyzer_normalizer_maps_unicode_apostrophe_boundaries");
    register_test(test_analyzer_normalizer_empty_input, "analyzer_normalizer_empty_input");
    register_test(test_analyzer_normalizer_owns_its_result,
                  "analyzer_normalizer_owns_its_result");
    register_test(test_analyzer_simple_segmentation, "analyzer_simple_segmentation");
    register_test(test_analyzer_multiple_paths, "analyzer_multiple_paths");
    register_test(test_analyzer_invalid_tail, "analyzer_invalid_tail");
    register_test(test_analyzer_incomplete_tail, "analyzer_incomplete_tail");
    register_test(test_analyzer_apostrophe_hard_boundary,
                  "analyzer_apostrophe_hard_boundary");
    register_test(test_analyzer_limits_prune_edges_and_paths,
                  "analyzer_limits_prune_edges_and_paths");
    register_test(test_analyzer_long_input_pruning, "analyzer_long_input_pruning");
    register_test(test_analyzer_empty_segmentation, "analyzer_empty_segmentation");
    register_test(test_analyzer_fuzzy_exact_edges_unchanged,
                  "analyzer_fuzzy_exact_edges_unchanged");
    register_test(test_analyzer_fuzzy_zong_to_zhong,
                  "analyzer_fuzzy_zong_to_zhong");
    register_test(test_analyzer_fuzzy_cost_prefers_exact,
                  "analyzer_fuzzy_cost_prefers_exact");
    register_test(test_analyzer_fuzzy_disabled, "analyzer_fuzzy_disabled");
    register_test(test_analyzer_fuzzy_expansion_limits,
                  "analyzer_fuzzy_expansion_limits");
    register_test(test_analyzer_fuzzy_rule_configuration,
                  "analyzer_fuzzy_rule_configuration");
    register_test(test_analyzer_fuzzy_apostrophe_boundary,
                  "analyzer_fuzzy_apostrophe_boundary");
    register_test(test_analyzer_pipeline_nihao, "analyzer_pipeline_nihao");
    register_test(test_analyzer_pipeline_zhongguo_exact,
                  "analyzer_pipeline_zhongguo_exact");
    register_test(test_analyzer_pipeline_fuzzy_zongguo,
                  "analyzer_pipeline_fuzzy_zongguo");
    register_test(test_analyzer_pipeline_apostrophe_xian,
                  "analyzer_pipeline_apostrophe_xian");
    register_test(test_analyzer_pipeline_invalid_utf8_owns_result,
                  "analyzer_pipeline_invalid_utf8_owns_result");
    register_test(test_analyzer_pipeline_long_input_pruning,
                  "analyzer_pipeline_long_input_pruning");
    register_test(test_analyzer_pipeline_empty_and_concurrent,
                  "analyzer_pipeline_empty_and_concurrent");

    // Analyzer candidate generation tests
    register_test(test_candidate_generator_nihao_span_lookup,
                  "candidate_generator_nihao_span_lookup");
    register_test(test_candidate_generator_zhongguo,
                  "candidate_generator_zhongguo");
    register_test(test_candidate_generator_multiple_candidates,
                  "candidate_generator_multiple_candidates");
    register_test(test_candidate_generator_unknown_pinyin,
                  "candidate_generator_unknown_pinyin");
    register_test(test_candidate_generator_frequency_ordering,
                  "candidate_generator_frequency_ordering");
    register_test(test_candidate_generator_deterministic_tie,
                  "candidate_generator_deterministic_tie");
    register_test(test_candidate_generator_fuzzy_cost,
                  "candidate_generator_fuzzy_cost");
    register_test(test_candidate_generator_long_input_pruning,
                  "candidate_generator_long_input_pruning");

    // Runtime candidate pipeline tests
    register_test(test_candidate_pipeline_nihao,
                  "candidate_pipeline_nihao");

    // Analyzer candidate pipeline / decoder adapter integration tests
    register_test(test_decoder_integration_nihao_pipeline,
                  "decoder_integration_nihao_pipeline");
    register_test(test_decoder_integration_zhongguo_pipeline,
                  "decoder_integration_zhongguo_pipeline");
    register_test(test_decoder_integration_multi_span_combination,
                  "decoder_integration_multi_span_combination");
    register_test(test_decoder_integration_multiple_candidate_ranking,
                  "decoder_integration_multiple_candidate_ranking");
    register_test(test_decoder_integration_fuzzy_candidate,
                  "decoder_integration_fuzzy_candidate");
    register_test(test_decoder_integration_top_k,
                  "decoder_integration_top_k");
    register_test(test_decoder_integration_deterministic,
                  "decoder_integration_deterministic");
    register_test(test_decoder_integration_empty_input,
                  "decoder_integration_empty_input");
    register_test(test_decoder_integration_unknown_input,
                  "decoder_integration_unknown_input");

    // Dictionary tests
    register_test(test_memory_dict_exact_match, "memory_dict_exact_match");
    register_test(test_memory_dict_prefix_match, "memory_dict_prefix_match");
    register_test(test_memory_dict_sort_by_frequency, "memory_dict_sort_by_frequency");
    register_test(test_memory_dict_no_match, "memory_dict_no_match");
    register_test(test_memory_dict_limit, "memory_dict_limit");

    // Embedded dict tests
    register_test(test_embedded_dict_real_data, "embedded_dict_real_data");

    // Decoder tests
    register_test(test_dag_basic, "dag_basic");
    register_test(test_dag_has_path, "dag_has_path");
    register_test(test_viterbi_basic, "viterbi_basic");
    register_test(test_decoder_basic, "decoder_basic");
    register_test(test_decoder_long_sentence, "decoder_long_sentence");
    register_test(test_decoder_multiple_candidates, "decoder_multiple_candidates");
    register_test(test_decoder_empty, "decoder_empty");

    // Candidate ranker tests
    register_test(test_ranker_frequency_ordering, "ranker_frequency_ordering");
    register_test(test_ranker_complete_word_preference, "ranker_complete_word_preference");
    register_test(test_ranker_stable_sorting, "ranker_stable_sorting");
    register_test(test_ranker_decoder_integration_zhongguo, "ranker_decoder_integration_zhongguo");
    register_test(test_ranker_decoder_integration_complete_word, "ranker_decoder_integration_complete_word");

    // Unified ranker tests
    register_test(test_ranking_feature_clamp_and_sanitize, "ranking_feature_clamp_and_sanitize");
    register_test(test_ranking_config_clamp_and_sanitize, "ranking_config_clamp_and_sanitize");
    register_test(test_unified_ranker_positive_weighted_sum, "unified_ranker_positive_weighted_sum");
    register_test(test_unified_ranker_weight_switch_reverses_ordering,
                  "unified_ranker_weight_switch_reverses_ordering");
    register_test(test_unified_ranker_sanitizes_invalid_values,
                  "unified_ranker_sanitizes_invalid_values");
    register_test(test_feature_extractor_default_language_model_is_zero,
                  "feature_extractor_default_language_model_is_zero");
    register_test(test_feature_extractor_language_model_provider_is_positive_and_bounded,
                  "feature_extractor_language_model_provider_is_positive_and_bounded");
    register_test(test_unified_candidate_ranker_preserves_default_ordering,
                  "unified_candidate_ranker_preserves_default_ordering");
    register_test(test_unified_candidate_ranker_user_learning_boosts_only_injected_dictionary,
                  "unified_candidate_ranker_user_learning_boosts_only_injected_dictionary");
    register_test(test_unified_candidate_ranker_default_lm_weight_without_provider_changes_nothing,
                  "unified_candidate_ranker_default_lm_weight_without_provider_changes_nothing");
    register_test(test_unified_expression_score_and_history_change_expression_order,
                  "unified_expression_score_and_history_change_expression_order");
    register_test(test_unified_expression_ranking_does_not_change_normal_candidate_scores,
                  "unified_expression_ranking_does_not_change_normal_candidate_scores");
    register_test(test_unified_expression_equal_scores_preserve_provider_order,
                  "unified_expression_equal_scores_preserve_provider_order");

    // User dictionary tests
    register_test(test_userdict_new_word_learning, "userdict_new_word_learning");
    register_test(test_userdict_repeated_learning, "userdict_repeated_learning");
    register_test(test_userdict_repeated_selection_improves_ranking, "userdict_repeated_selection_improves_ranking");
    register_test(test_userdict_ranker_integration, "userdict_ranker_integration");
    register_test(test_userdict_empty_does_not_change_ranking, "userdict_empty_does_not_change_ranking");
    register_test(test_userdict_bonus_requires_injection, "userdict_bonus_requires_injection");
    register_test(test_userdict_rejects_invalid_learning, "userdict_rejects_invalid_learning");
    register_test(test_userdict_bonus_is_bounded_and_nonnegative, "userdict_bonus_is_bounded_and_nonnegative");

    // User dictionary persistence tests
    register_test(test_userdict_constructor_auto_load, "userdict_constructor_auto_load");
    register_test(test_userdict_missing_file_success, "userdict_missing_file_success");
    register_test(test_userdict_empty_file_success, "userdict_empty_file_success");
    register_test(test_userdict_corrupted_lines_are_skipped, "userdict_corrupted_lines_are_skipped");
    register_test(test_userdict_save_and_reload, "userdict_save_and_reload");
    register_test(test_userdict_atomic_save_preserves_existing_file, "userdict_atomic_save_preserves_existing_file");
    register_test(test_userdict_rejects_unserializable_fields, "userdict_rejects_unserializable_fields");
    register_test(test_userdict_load_failure_is_observable_and_preserves_memory, "userdict_load_failure_is_observable_and_preserves_memory");
    register_test(test_memory_storage_save_load_snapshot, "memory_storage_save_load_snapshot");
    register_test(test_memory_storage_user_dictionary_learn_load_save, "memory_storage_user_dictionary_learn_load_save");
    register_test(test_file_storage_persistence_restore, "file_storage_persistence_restore");
    register_test(test_userdict_storage_constructor_api_and_ranker_restore, "userdict_storage_constructor_api_and_ranker_restore");


    // Lexicon tests
    register_test(test_word_entry_create, "word_entry_create");
    register_test(test_word_entry_full_pinyin, "word_entry_full_pinyin");
    register_test(test_word_entry_equality, "word_entry_equality");
    register_test(test_lex_trie_insert_exact, "lex_trie_insert_exact");
    register_test(test_lex_trie_search_no_match, "lex_trie_search_no_match");
    register_test(test_lex_trie_prefix_search, "lex_trie_prefix_search");
    register_test(test_lex_trie_multiple_entries_same_key, "lex_trie_multiple_entries_same_key");
    register_test(test_lex_trie_entry_count, "lex_trie_entry_count");
    register_test(test_loader_basic, "loader_basic");
    register_test(test_loader_nihao_exists, "loader_nihao_exists");
    register_test(test_loader_zhongguo_exists, "loader_zhongguo_exists");
    register_test(test_lexicon_dict_search_exact, "lexicon_dict_search_exact");
    register_test(test_lexicon_dict_search_prefix, "lexicon_dict_search_prefix");
    register_test(test_lexicon_dict_from_loader, "lexicon_dict_from_loader");
    register_test(test_lexicon_dict_open_loads_text_file,
                  "lexicon_dict_open_loads_text_file");
    register_test(test_legacy_static_dictionary_adapter,
                  "legacy_static_dictionary_adapter");
    register_test(test_decoder_with_lexicon_nihao, "decoder_with_lexicon_nihao");
    register_test(test_decoder_with_lexicon_zhongguo, "decoder_with_lexicon_zhongguo");
    register_test(test_decoder_with_lexicon_women, "decoder_with_lexicon_women");
    register_test(test_decoder_with_lexicon_multi_path, "decoder_with_lexicon_multi_path");
    register_test(test_decoder_with_lexicon_ninhao, "decoder_with_lexicon_ninhao");
    register_test(test_ndict_static_dictionary_exact_and_prefix,
                  "ndict_static_dictionary_exact_and_prefix");
    register_test(test_ndict_static_dictionary_jianpin_lookup,
                  "ndict_static_dictionary_jianpin_lookup");
    register_test(test_ndict_rejects_corrupted_header,
                  "ndict_rejects_corrupted_header");
    register_test(test_ndict_candidate_pipeline_uses_static_dictionary,
                  "ndict_candidate_pipeline_uses_static_dictionary");
    register_test(test_ndict_composite_dictionary_deduplicates,
                  "ndict_composite_dictionary_deduplicates");
    register_test(test_ndict_engine_uses_static_dictionary,
                  "ndict_engine_uses_static_dictionary");

    // Ranker v2 tests (ranker_v2_test.cpp)
    register_test(test_ranker_config_defaults, "ranker_config_defaults");
    register_test(test_ranker_config_custom_weights, "ranker_config_custom_weights");
    register_test(test_score_feature_total_matches_components,
                  "score_feature_total_matches_components");
    register_test(test_high_frequency_ranked_first, "high_frequency_ranked_first");
    register_test(test_ngram_changes_ranking, "ngram_changes_ranking");
    register_test(test_length_penalty_multi_segment, "length_penalty_multi_segment");
    register_test(test_ranker_config_is_ranking_weights,
                  "ranker_config_is_ranking_weights");

    // Candidate category compatibility tests (ranker_category_test.cpp)
    register_test(test_category_default_weights_exist,
                  "category_default_weights_exist");
    register_test(test_category_total_uses_cached_final_score,
                  "category_total_uses_cached_final_score");
    register_test(test_category_default_tag_is_common,
                  "category_default_tag_is_common");
    register_test(test_category_tag_can_be_brand,
                  "category_tag_can_be_brand");
    register_test(test_category_score_zero_for_common_uses_cached_final_score,
                  "category_score_zero_for_common_uses_cached_final_score");
    register_test(test_category_ranking_weights_configurable,
                  "category_ranking_weights_configurable");
    register_test(test_category_rank_config_api_compatibility,
                  "category_rank_config_api_compatibility");

    // Language intelligence tests
    register_test(test_ngram_loader_and_queries, "ngram_loader_and_queries");
    register_test(test_ngram_loader_rejects_invalid_version_and_crc,
                  "ngram_loader_rejects_invalid_version_and_crc");
    register_test(test_ngram_builder_runtime_compatibility,
                  "ngram_builder_runtime_compatibility");
    register_test(test_ngram_backoff, "ngram_backoff");
    register_test(test_ranker_language_model_ordering,
                  "ranker_language_model_ordering");

    // Ninekey tests
    register_test(test_ninekey_nihao, "ninekey_nihao");
    register_test(test_ninekey_invalid_digits, "ninekey_invalid_digits");
    register_test(test_ninekey_empty_input, "ninekey_empty_input");
    register_test(test_ninekey_no_match, "ninekey_no_match");
    register_test(test_ninekey_limit, "ninekey_limit");
    register_test(test_ninekey_zhongguo, "ninekey_zhongguo");

    // Pinyin splitter tests
    register_test(test_normalize_basic, "normalize_basic");
    register_test(test_trie_basic, "trie_basic");
    register_test(test_splitter_nihao, "splitter_nihao");
    register_test(test_splitter_xian, "splitter_xian");
    register_test(test_fuzzy_basic, "fuzzy_basic");
    register_test(test_splitter_empty, "splitter_empty");
    register_test(test_splitter_long, "splitter_long");
    register_test(test_splitter_apostrophe, "splitter_apostrophe");

    for (int i = 0; i < g_test_count; ++i) {
        if (argc > 1 && std::strcmp(g_tests[i].name, argv[1]) != 0) {
            continue;
        }
        printf("[ RUN  ] %s\n", g_tests[i].name);
        fflush(stdout);
        g_tests[i].func();
    }

    printf("\n=== Results ===\n");
    printf("Total:  %d\n", g_test_count);

    return 0;
}
