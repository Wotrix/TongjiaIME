# nian-ime/CMakeLists.txt
# 顶层构建：纯 C++17，零平台依赖

cmake_minimum_required(VERSION 3.25)
project(nian-ime
    VERSION 0.2.4
    LANGUAGES CXX
    DESCRIPTION "NianIME Cross-Platform Core Engine"
)

# === 编译标准 ===
set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

# === 编译选项 ===
add_library(nian_core_warnings INTERFACE)
target_compile_options(nian_core_warnings INTERFACE
    $<$<CXX_COMPILER_ID:MSVC>:/W4 /WX /utf-8>
    $<$<NOT:$<CXX_COMPILER_ID:MSVC>>:-Wall -Wextra -Wpedantic -Werror>
)

# === 核心引擎库 ===
add_library(nian_core STATIC)

target_include_directories(nian_core
    PUBLIC
        $<BUILD_INTERFACE:${CMAKE_CURRENT_SOURCE_DIR}/include>
    PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR}/src
)

target_link_libraries(nian_core
    PRIVATE nian_core_warnings
)

target_sources(nian_core
    PRIVATE
        # base
        src/base/unicode.cpp
        src/base/hash.cpp
        src/base/logger.cpp

        # engine
        src/engine/nian_split.cpp
        src/engine/nian_direct.cpp
        src/engine/nian_dict_memory.cpp
        src/engine/nian_dict_embedded.cpp

        # input/decoder
        src/input/decoder/dag.cpp
        src/input/decoder/viterbi.cpp
        src/input/decoder/decoder.cpp
        src/input/decoder/decoder_adapter.cpp

        # input/analyzer
        src/input/analyzer/analyzer.cpp
        src/input/analyzer/adapters/legacy_split_adapter.cpp
        src/input/analyzer/normalization/normalizer.cpp
        src/input/analyzer/syllable/inventory.cpp
        src/input/analyzer/resources.cpp
        src/input/analyzer/segmentation/segmenter.cpp
        src/input/analyzer/fuzzy/fuzzy_expander.cpp

        # input/pinyin
        src/input/pinyin/syllable/trie.cpp
        src/input/pinyin/normalize/normalize.cpp
        src/input/pinyin/fuzzy/fuzzy_match.cpp
        src/input/pinyin/splitter/splitter.cpp

        # input/lexicon
        src/input/lexicon/trie.cpp
        src/input/lexicon/dictionary.cpp
        src/input/lexicon/loader.cpp
        src/input/lexicon/ndict_format.cpp
        src/input/lexicon/ndict_loader.cpp
        src/input/lexicon/static_dictionary.cpp
        src/input/lexicon/composite_dictionary.cpp

        # input/language
        src/input/language/ngram_model.cpp
        src/input/language/ngram_loader.cpp
        src/input/language/composite_language_model.cpp
        src/input/expression/emotion_detector.cpp
        src/input/expression/expression_provider.cpp
        src/input/expression/expression_ranker.cpp
        src/input/expression/expression_json.cpp
        src/input/expression/scenario_detector.cpp
        src/input/expression/expression_context_analyzer.cpp
        src/input/expression/expression_knowledge_base.cpp
        src/input/expression/expression_candidate_generator.cpp
        src/input/expression/expression_recommendation_engine.cpp

        # input
        src/input/pinyin/engine.cpp
                        src/input/dictionary/static_dict.cpp
                        src/input/candidate/candidate_generator.cpp
        src/input/pipeline/candidate_pipeline.cpp
                src/input/ranker/ranking_feature.cpp
                src/input/ranker/unified_ranker.cpp
                src/input/ranker/feature_extractor.cpp
                src/input/ranker/ranker.cpp
        src/input/userdict/user_dictionary.cpp
        src/input/userdict/memory_storage.cpp
        src/input/userdict/file_storage.cpp
        src/input/context.cpp

        # ai
        src/ai/enhancer.cpp
        src/ai/adapter/local.cpp
        src/ai/adapter/remote.cpp
        src/ai/prompt/builder.cpp
        src/ai/stream/parser.cpp
        src/ai/stream/buffer.cpp

        # voice
        src/voice/state_machine.cpp
        src/voice/input_integrator.cpp
        src/voice/post_processor.cpp

        # core
        src/core/engine.cpp
        src/core/session.cpp
        src/core/config.cpp

        # c_api
        src/c_api/nian_ime_api.cpp
)

# === 平台判定：仅编译对应适配层 ===
if(WIN32)
    target_compile_definitions(nian_core PRIVATE NIAN_PLATFORM_WINDOWS)
elseif(APPLE)
    target_compile_definitions(nian_core PRIVATE NIAN_PLATFORM_MACOS)
elseif(ANDROID)
    target_compile_definitions(nian_core PRIVATE NIAN_PLATFORM_ANDROID)
elseif(IOS)
    target_compile_definitions(nian_core PRIVATE NIAN_PLATFORM_IOS)
endif()

# === 测试 ===
option(NIAN_BUILD_TESTS "Build unit tests" ON)
if(NIAN_BUILD_TESTS)
    enable_testing()
    add_subdirectory(tests)
endif()

option(NIAN_BUILD_EXPRESSION_RECOMMENDATION_TESTS
    "Build focused Expression Recommendation Engine tests" OFF)
if(NIAN_BUILD_EXPRESSION_RECOMMENDATION_TESTS)
    enable_testing()
    add_executable(nian_expression_recommendation_tests
        tests/unit/test_expression_recommendation.cpp)
    target_link_libraries(nian_expression_recommendation_tests PRIVATE nian_core)
    target_include_directories(nian_expression_recommendation_tests PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR}/src)
    target_compile_options(nian_expression_recommendation_tests PRIVATE
        "$<$<CXX_COMPILER_ID:MSVC>:/FI${CMAKE_CURRENT_SOURCE_DIR}/tests/unit/assertions_enabled.h>"
        $<$<CXX_COMPILER_ID:MSVC>:/utf-8>
        $<$<NOT:$<CXX_COMPILER_ID:MSVC>>:-UNDEBUG>)
    add_test(NAME expression-recommendation-unit
             COMMAND nian_expression_recommendation_tests)
    set_tests_properties(expression-recommendation-unit PROPERTIES
        WORKING_DIRECTORY "${CMAKE_CURRENT_SOURCE_DIR}")
endif()

# === 基准测试 ===
# === Demo ===
add_subdirectory(tools/demo)

option(NIAN_BUILD_NGRAM_RUNTIME_EVAL "Build offline N-gram runtime evaluator" OFF)
if(NIAN_BUILD_NGRAM_RUNTIME_EVAL)
    add_subdirectory(tools/ngram_runtime_eval)
endif()

option(NIAN_BUILD_BENCHMARKS "Build benchmarks" OFF)
if(NIAN_BUILD_BENCHMARKS)
    add_subdirectory(benchmarks)
endif()

# === 导出目标 ===
include(GNUInstallDirs)
install(TARGETS nian_core
    EXPORT nian_core-targets
    ARCHIVE DESTINATION ${CMAKE_INSTALL_LIBDIR}
)
install(DIRECTORY include/ DESTINATION ${CMAKE_INSTALL_INCLUDEDIR})
