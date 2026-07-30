# nian-ime-core/tests/CMakeLists.txt

add_compile_options($<$<CXX_COMPILER_ID:MSVC>:/utf-8>)
find_package(Python3 REQUIRED COMPONENTS Interpreter)

set(NIAN_NGRAM_BUILDER_MODEL
    "${CMAKE_CURRENT_BINARY_DIR}/generated/ngram_builder_fixture.ngram")
set(NIAN_NGRAM_BUILDER_PRUNED_MODEL
    "${CMAKE_CURRENT_BINARY_DIR}/generated/ngram_builder_pruned_fixture.ngram")
set(NIAN_NGRAM_BUILDER_DEPENDS
    "${PROJECT_SOURCE_DIR}/tools/ngram_builder/build_ngram.py"
    "${PROJECT_SOURCE_DIR}/tools/ngram_builder/cleaner.py"
    "${PROJECT_SOURCE_DIR}/tools/ngram_builder/counter.py"
    "${PROJECT_SOURCE_DIR}/tools/ngram_builder/ngram_format.py"
    "${PROJECT_SOURCE_DIR}/tools/ngram_builder/probability.py"
    "${PROJECT_SOURCE_DIR}/tools/ngram_builder/report.py"
    "${PROJECT_SOURCE_DIR}/tools/ngram_builder/tokenizer.py"
    "${CMAKE_CURRENT_SOURCE_DIR}/unit/data/ngram_builder_corpus.txt")

add_custom_command(
    OUTPUT "${NIAN_NGRAM_BUILDER_MODEL}"
    COMMAND "${CMAKE_COMMAND}" -E make_directory
            "${CMAKE_CURRENT_BINARY_DIR}/generated"
    COMMAND "${Python3_EXECUTABLE}"
            "${PROJECT_SOURCE_DIR}/tools/ngram_builder/build_ngram.py"
            --input "${CMAKE_CURRENT_SOURCE_DIR}/unit/data/ngram_builder_corpus.txt"
            --output "${NIAN_NGRAM_BUILDER_MODEL}"
            --order 3
    DEPENDS ${NIAN_NGRAM_BUILDER_DEPENDS}
    VERBATIM)

add_custom_target(nian_ngram_builder_fixture
    DEPENDS "${NIAN_NGRAM_BUILDER_MODEL}")

add_custom_command(
    OUTPUT "${NIAN_NGRAM_BUILDER_PRUNED_MODEL}"
    COMMAND "${CMAKE_COMMAND}" -E make_directory "${CMAKE_CURRENT_BINARY_DIR}/generated"
    COMMAND "${Python3_EXECUTABLE}" "${PROJECT_SOURCE_DIR}/tools/ngram_builder/build_ngram.py"
            --input "${CMAKE_CURRENT_SOURCE_DIR}/unit/data/ngram_builder_corpus.txt"
            --output "${NIAN_NGRAM_BUILDER_PRUNED_MODEL}"
            --order 3 --max-vocabulary 5 --min-bigram-count 2 --min-trigram-count 2
    DEPENDS ${NIAN_NGRAM_BUILDER_DEPENDS}
    VERBATIM)
add_custom_target(nian_ngram_builder_pruned_fixture
    DEPENDS "${NIAN_NGRAM_BUILDER_PRUNED_MODEL}")


add_executable(nian_tests
    unit/test_main.cpp
    unit/test_unicode.cpp
    unit/test_pinyin.cpp
    unit/test_nian_split.cpp
    unit/test_nian_direct.cpp
    unit/test_nian_dict.cpp
    unit/test_decoder.cpp
    unit/test_ranker.cpp
    unit/test_unified_ranker.cpp
    unit/test_userdict.cpp
    unit/test_userdict_persistence.cpp
    unit/test_userdict_storage.cpp
    unit/test_pinyin_splitter.cpp
    unit/test_lexicon.cpp
    unit/test_dictionary_compat.cpp
    unit/test_voice_state_machine.cpp
    unit/test_c_api.cpp
    unit/test_analyzer.cpp
    unit/test_candidate_generator.cpp
    unit/test_session_pipeline.cpp
    unit/test_candidate_pipeline.cpp
    unit/test_decoder_integration.cpp
    unit/test_ndict_runtime.cpp
    unit/test_expression.cpp
    unit/test_composite_language_model.cpp
    unit/test_ngram.cpp
    unit/ranker_v2_test.cpp
    unit/ranker_category_test.cpp
    unit/ninekey_test.cpp
)

add_dependencies(nian_tests nian_ngram_builder_fixture nian_ngram_builder_pruned_fixture)
target_link_libraries(nian_tests PRIVATE nian_core)

# The test suite uses standard assert(); keep assertions active in every
# configuration, including Release builds that normally define NDEBUG.
target_compile_options(nian_tests PRIVATE
    "$<$<CXX_COMPILER_ID:MSVC>:/FI${CMAKE_CURRENT_SOURCE_DIR}/unit/assertions_enabled.h>"
    $<$<NOT:$<CXX_COMPILER_ID:MSVC>>:-UNDEBUG>
)

target_include_directories(nian_tests PRIVATE ${CMAKE_CURRENT_SOURCE_DIR}/../src)

target_compile_definitions(nian_tests PRIVATE
    NIAN_TEST_DATA_DIR="${PROJECT_SOURCE_DIR}/data"
    NIAN_TEST_TEMP_DIR="${CMAKE_CURRENT_BINARY_DIR}/tmp"
    NIAN_TEST_NGRAM_BUILDER_MODEL="${NIAN_NGRAM_BUILDER_MODEL}"
    NIAN_TEST_NGRAM_BUILDER_PRUNED_MODEL="${NIAN_NGRAM_BUILDER_PRUNED_MODEL}"
)

add_test(NAME nian_unit_tests COMMAND nian_tests)
