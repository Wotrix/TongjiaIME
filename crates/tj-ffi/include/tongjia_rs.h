#ifndef TONGJIA_RS_FFI_H_
#define TONGJIA_RS_FFI_H_

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct TjEngineHandle TjEngineHandle;
typedef struct TjSessionHandle TjSessionHandle;

TjEngineHandle* tj_engine_open(const char* dict_path_utf8, const char* lm_path_utf8);
void tj_engine_destroy(TjEngineHandle* engine);

TjSessionHandle* tj_session_create(const TjEngineHandle* engine, const char* userdb_path_utf8);
void tj_session_destroy(TjSessionHandle* handle);

/* 返回 UTF-8 JSON 字符串，调用方需使用 tj_string_free 释放 */
char* tj_session_handle_char_json(TjSessionHandle* handle, uint32_t codepoint, int shift_held);

/* action_code: 1=Backspace, 2=Enter, 3=Escape, 4=Left, 5=Right, 6=ShiftTap, 7=TogglePunct */
char* tj_session_handle_special_json(TjSessionHandle* handle, int action_code);
char* tj_session_select_json(TjSessionHandle* handle, int index);

void tj_string_free(char* ptr);

#ifdef __cplusplus
}
#endif

#endif /* TONGJIA_RS_FFI_H_ */
