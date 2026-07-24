// nian-ime-core/src/ai/ai_enhancer_interface.h





#ifndef NIAN_AI_ENHANCER_INTERFACE_H_
#define NIAN_AI_ENHANCER_INTERFACE_H_

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string>
#include <string_view>
#include <vector>


#include "base/status.h"


namespace nian::ai {

    using base::Status;


using AiResultCallback = void(*)(const char* result, size_t len, void* user_data);


class IAiEnhancer {
public:
    virtual ~IAiEnhancer() = default;


    virtual Status Enhance(
        const char* input,
        size_t input_len,
        const char* scene,
        size_t scene_len,
        char* output,
        size_t output_buf_len,
        size_t* output_written
    ) = 0;


    virtual Status AsyncEnhance(
        const char* input,
        size_t input_len,
        const char* scene,
        size_t scene_len,
        AiResultCallback callback,
        void* user_data
    ) = 0;


    virtual void Cancel() = 0;
};


IAiEnhancer* CreateAiEnhancer();
void DestroyAiEnhancer(IAiEnhancer* instance);

} // namespace nian::ai

#endif // NIAN_AI_ENHANCER_INTERFACE_H_
