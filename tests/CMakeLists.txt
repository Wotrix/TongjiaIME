# nian-ime-core/tests/CMakeLists.txt

add_compile_options($<$<CXX_COMPILER_ID:MSVC>:/utf-8>)

add_executable(nian_tests
    unit/test_main.cpp
    unit/test_unicode.cpp
    unit/test_pinyin.cpp
    unit/test_nian_split.cpp
    unit/test_nian_direct.cpp
    unit/test_nian_dict.cpp
    unit/test_decoder.cpp
    unit/test_ranker.cpp
    unit/test_userdict.cpp
    unit/test_userdict_persistence.cpp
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
    unit/test_ngram.cpp
)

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
)

add_test(NAME nian_unit_tests COMMAND nian_tests)
