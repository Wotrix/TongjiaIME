// nian-ime-core/src/ai/adapter_interface.h




#ifndef NIAN_AI_ADAPTER_INTERFACE_H_
#define NIAN_AI_ADAPTER_INTERFACE_H_

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string>
#include <string_view>
#include <vector>


#include "base/status.h"


namespace nian::ai {

    using base::Status;


class IAiAdapter {
public:
    virtual ~IAiAdapter() = default;


    virtual Status Init(const char* config_json, size_t len) = 0;


    virtual Status Infer(
        const char* prompt, size_t prompt_len,
        char* output, size_t buf_len, size_t* written
    ) = 0;


    virtual Status InferStream(
        const char* prompt, size_t prompt_len,
        void (*callback)(const char* chunk, size_t len, bool is_final, void* user_data),
        void* user_data
    ) = 0;


    virtual void Cancel() = 0;
};

} // namespace nian::ai

#endif // NIAN_AI_ADAPTER_INTERFACE_H_
