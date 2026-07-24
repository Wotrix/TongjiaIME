// nian-ime-core/include/nian_ime/nian_ime.h


//



#ifndef NIAN_IME_H_
#define NIAN_IME_H_

#include <stddef.h>
#include <stdint.h>



#ifndef NIAN_EXPORT
#define NIAN_EXPORT
#endif


#ifdef __cplusplus
extern "C" {
#endif


typedef struct nian_engine*     nian_engine_t;
typedef struct nian_session*    nian_session_t;
typedef struct nian_config*     nian_config_t;
typedef struct nian_recognizer* nian_recognizer_t;


typedef int32_t nian_status_t;
#define NIAN_OK                     0
#define NIAN_ERROR_INVALID_PARAM   -1
#define NIAN_ERROR_OUT_OF_MEMORY   -2
#define NIAN_ERROR_NOT_INITIALIZED -3
#define NIAN_ERROR_ENGINE_FAIL     -100
#define NIAN_ERROR_AI_UNAVAILABLE  -200
#define NIAN_ERROR_VOICE_ERROR     -300



NIAN_EXPORT nian_status_t nian_engine_create(
    const nian_config_t config,
    nian_engine_t* out_engine
);

NIAN_EXPORT void nian_engine_destroy(nian_engine_t engine);



NIAN_EXPORT nian_status_t nian_session_create(
    nian_engine_t engine,
    nian_session_t* out_session
);

NIAN_EXPORT void nian_session_destroy(nian_session_t session);



NIAN_EXPORT nian_status_t nian_session_handle_key(
    nian_session_t session,
    uint32_t keycode,
    uint32_t modifiers,
    char* out_composition,
    size_t out_composition_buf_len,
    size_t* out_composition_written,
    char* out_candidates,
    size_t out_candidates_buf_len,
    size_t* out_candidates_written
);

NIAN_EXPORT nian_status_t nian_session_commit_candidate(
    nian_session_t session,
    size_t candidate_index
);



typedef void (*nian_ai_callback)(
    const char* result,
    size_t len,
    void* user_data
);

typedef void (*nian_voice_callback)(
    const char* text,
    size_t len,
    int is_final,
    void* user_data
);



NIAN_EXPORT nian_status_t nian_session_request_ai_completion(
    nian_session_t session,
    nian_ai_callback callback,
    void* user_data
);



typedef nian_recognizer_t (*nian_create_recognizer_func)(void);

NIAN_EXPORT nian_status_t nian_engine_set_voice_recognizer_factory(
    nian_engine_t engine,
    nian_create_recognizer_func factory
);

NIAN_EXPORT nian_status_t nian_session_start_voice(
    nian_session_t session,
    nian_voice_callback callback,
    void* user_data
);

NIAN_EXPORT nian_status_t nian_session_feed_audio(
    nian_session_t session,
    const int16_t* samples,
    size_t sample_count,
    uint32_t sample_rate
);

NIAN_EXPORT nian_status_t nian_session_stop_voice(nian_session_t session);

#ifdef __cplusplus
} // extern "C"
#endif

#endif // NIAN_IME_H_
