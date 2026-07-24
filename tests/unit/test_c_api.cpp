// nian-ime-core/tests/unit/test_c_api.cpp
#include "nian_ime/nian_ime.h"
#include <cstdio>
#include <cassert>
#include <string>

void test_c_api_create_engine() {
    nian_engine_t engine = nullptr;
    auto status = nian_engine_create(nullptr, &engine);
    assert(status == NIAN_OK);
    assert(engine != nullptr);
    nian_engine_destroy(engine);
    printf("[  OK  ] c_api_create_engine\n");
}

void test_c_api_create_session() {
    nian_engine_t engine = nullptr;
    nian_engine_create(nullptr, &engine);

    nian_session_t session = nullptr;
    auto status = nian_session_create(engine, &session);
    assert(status == NIAN_OK);
    assert(session != nullptr);

    nian_session_destroy(session);
    nian_engine_destroy(engine);
    printf("[  OK  ] c_api_create_session\n");
}

void test_c_api_handle_key() {
    nian_engine_t engine = nullptr;
    nian_engine_create(nullptr, &engine);

    nian_session_t session = nullptr;
    nian_session_create(engine, &session);

    char composition[256] = {0};
    char candidates[1024] = {0};
    size_t comp_len = 0, cand_len = 0;

    auto status = nian_session_handle_key(session, 'n', 0,
        composition, sizeof(composition), &comp_len,
        candidates, sizeof(candidates), &cand_len);
    assert(status == NIAN_OK);

    nian_session_destroy(session);
    nian_engine_destroy(engine);
    printf("[  OK  ] c_api_handle_key\n");
}

void test_c_api_null_param() {
    auto status = nian_engine_create(nullptr, nullptr);
    assert(status == NIAN_ERROR_INVALID_PARAM);
    printf("[  OK  ] c_api_null_param\n");
}
void test_c_api_commit_candidate() {
    nian_engine_t engine = nullptr;
    nian_engine_create(nullptr, &engine);

    nian_session_t session = nullptr;
    nian_session_create(engine, &session);

    char composition[256] = {0};
    char candidates[1024] = {0};
    size_t comp_len = 0, cand_len = 0;

    for (char ch : std::string("nihao")) {
        nian_session_handle_key(session, static_cast<uint32_t>(ch), 0,
            composition, sizeof(composition), &comp_len,
            candidates, sizeof(candidates), &cand_len);
    }

    auto status = nian_session_commit_candidate(session, 0);
    assert(status == NIAN_OK);

    nian_session_destroy(session);
    nian_engine_destroy(engine);
    printf("[  OK  ] c_api_commit_candidate\n");
}

