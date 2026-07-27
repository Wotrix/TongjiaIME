if(NOT NIAN_BUILD_NGRAM_RUNTIME_EVAL)
    return()
endif()

add_executable(nian_ngram_runtime_eval
    main.cpp
)

target_link_libraries(nian_ngram_runtime_eval
    PRIVATE
        nian_core
        nian_core_warnings
)

target_include_directories(nian_ngram_runtime_eval
    PRIVATE
        ${PROJECT_SOURCE_DIR}/src
)

# Allow quick local runs without full test suite
add_test(
    NAME ngram-runtime-eval
    COMMAND nian_ngram_runtime_eval
        --model ${PROJECT_SOURCE_DIR}/tools/ngram_builder/tests/fixtures/golden.ngram
        --cases ${CMAKE_CURRENT_SOURCE_DIR}/ranking_cases.tsv
        --output ${CMAKE_CURRENT_BINARY_DIR}/ranking_report.json
)
