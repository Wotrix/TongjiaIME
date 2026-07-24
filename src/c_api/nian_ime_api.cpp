// nian-ime-core/src/c_api/nian_ime_api.cpp


#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string>
#include <vector>
#include <cstdio>
#include "nian_ime/nian_ime.h"
#include "core/engine.h"
#include "core/session.h"
#include "core/config.h"
#include "base/logger.h"

using namespace nian;


#define nian_memcpy ::memcpy



nian_status_t nian_engine_create(const nian_config_t config, nian_engine_t* out_engine) {
    if (!out_engine) return NIAN_ERROR_INVALID_PARAM;

    auto* engine = core::Engine::GetInstance();
    core::EngineConfig engine_config;
    engine_config.enable_ai = false;

    if (config) {

    }

    auto status = engine->Init(engine_config);
    if (status != base::kOk) return static_cast<nian_status_t>(status);

    *out_engine = reinterpret_cast<nian_engine_t>(engine);
    return NIAN_OK;
}

void nian_engine_destroy(nian_engine_t engine) {
    if (!engine) return;
    auto* e = reinterpret_cast<core::Engine*>(engine);
    e->Shutdown();
}



nian_status_t nian_session_create(nian_engine_t engine, nian_session_t* out_session) {
    if (!engine || !out_session) return NIAN_ERROR_INVALID_PARAM;

    auto* core_engine = reinterpret_cast<core::Engine*>(engine);
    if (!core_engine->IsInitialized()) return NIAN_ERROR_NOT_INITIALIZED;

    auto* session = new core::Session(*core_engine);
    auto status = session->Init();
    if (status != base::kOk) {
        delete session;
        return static_cast<nian_status_t>(status);
    }

    *out_session = reinterpret_cast<nian_session_t>(session);
    return NIAN_OK;
}

void nian_session_destroy(nian_session_t session) {
    delete reinterpret_cast<core::Session*>(session);
}



nian_status_t nian_session_handle_key(
    nian_session_t session,
    uint32_t keycode,
    uint32_t modifiers,
    char* out_composition,
    size_t out_composition_buf_len,
    size_t* out_composition_written,
    char* out_candidates,
    size_t out_candidates_buf_len,
    size_t* out_candidates_written) {

    if (!session) return NIAN_ERROR_INVALID_PARAM;

    auto* s = reinterpret_cast<core::Session*>(session);
    std::string composition;
    std::vector<input::Candidate> candidates;

    auto result = s->HandleKey(keycode, modifiers, composition, candidates);
    if (result != base::kOk) return static_cast<nian_status_t>(result);


    if (out_composition && out_composition_buf_len > 0) {
        size_t copy_len = (composition.size() < out_composition_buf_len - 1)
            ? composition.size() : out_composition_buf_len - 1;
        nian_memcpy(out_composition, composition.data(), copy_len);
        out_composition[copy_len] = '\0';
        if (out_composition_written) *out_composition_written = copy_len;
    }


    if (out_candidates && out_candidates_buf_len > 0) {
        std::string cand_str;
        for (size_t i = 0; i < candidates.size(); ++i) {
            if (i > 0) cand_str += '\n';
            cand_str += candidates[i].text;
        }
        size_t copy_len = (cand_str.size() < out_candidates_buf_len - 1)
            ? cand_str.size() : out_candidates_buf_len - 1;
        nian_memcpy(out_candidates, cand_str.data(), copy_len);
        out_candidates[copy_len] = '\0';
        if (out_candidates_written) *out_candidates_written = copy_len;
    }

    return NIAN_OK;
}

nian_status_t nian_session_commit_candidate(nian_session_t session, size_t candidate_index) {
    if (!session) return NIAN_ERROR_INVALID_PARAM;
    auto* s = reinterpret_cast<core::Session*>(session);
    return static_cast<nian_status_t>(s->CommitCandidate(candidate_index));
}



nian_status_t nian_session_request_ai_completion(
    nian_session_t session,
    nian_ai_callback callback,
    void* user_data) {

    if (!session) return NIAN_ERROR_INVALID_PARAM;
    auto* s = reinterpret_cast<core::Session*>(session);
    (void)s;
    auto* engine = core::Engine::GetInstance();
    auto* enhancer = engine->GetAiEnhancer();

    if (!enhancer) return NIAN_ERROR_AI_UNAVAILABLE;
    (void)callback;
    (void)user_data;


    return static_cast<nian_status_t>(enhancer->AsyncEnhance(
        nullptr, 0, "sentence_completion", 20, callback, user_data));
}



nian_status_t nian_engine_set_voice_recognizer_factory(
    nian_engine_t engine,
    nian_create_recognizer_func factory) {

    if (!engine) return NIAN_ERROR_INVALID_PARAM;
    auto* e = reinterpret_cast<core::Engine*>(engine);
    e->SetVoiceRecognizerFactory(reinterpret_cast<voice::CreateRecognizerFunc>(factory));
    return NIAN_OK;
}

nian_status_t nian_session_start_voice(
    nian_session_t session,
    nian_voice_callback callback,
    void* user_data) {

    if (!session) return NIAN_ERROR_INVALID_PARAM;
    auto* s = reinterpret_cast<core::Session*>(session);
    auto& sm = s->GetVoiceStateMachine();
    sm.OnEvent(voice::VoiceEvent::StartRecording);
    (void)callback;
    (void)user_data;
    return NIAN_OK;
}

nian_status_t nian_session_feed_audio(
    nian_session_t session,
    const int16_t* samples,
    size_t sample_count,
    uint32_t sample_rate) {

    if (!session || !samples) return NIAN_ERROR_INVALID_PARAM;
    (void)sample_count;
    (void)sample_rate;

    return NIAN_OK;
}

nian_status_t nian_session_stop_voice(nian_session_t session) {
    if (!session) return NIAN_ERROR_INVALID_PARAM;
    auto* s = reinterpret_cast<core::Session*>(session);
    auto& sm = s->GetVoiceStateMachine();
    sm.OnEvent(voice::VoiceEvent::StopRecording);
    return NIAN_OK;
}
