add_executable(nian_demo main.cpp)

target_include_directories(nian_demo PRIVATE
    ${CMAKE_SOURCE_DIR}/include
    ${CMAKE_SOURCE_DIR}/src
)

target_link_libraries(nian_demo PRIVATE nian_core)

target_compile_features(nian_demo PRIVATE cxx_std_17)
target_compile_options(nian_demo PRIVATE
    $<$<CXX_COMPILER_ID:MSVC>:/utf-8>
)

set_target_properties(nian_demo PROPERTIES
    RUNTIME_OUTPUT_DIRECTORY "${CMAKE_BINARY_DIR}/demo"
)
